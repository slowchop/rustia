#!/usr/bin/env python3
"""Build and execute linked AOT conformance shards. All temporary output stays under scratch."""
import argparse
from collections import Counter, defaultdict
import hashlib
import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def cargo_tools(repo, scratch, profile):
    target = scratch / "target"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_PROFILE_DEV_OPT_LEVEL="1",
               CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    args = ["cargo", "build", "--locked", "-p", "rustia-conformance", "--lib", "--bin",
            "rustia-emit-corpus", "--features", "compiled-corpus", "--message-format=json-render-diagnostics"]
    if profile == "release":
        args.append("--release")
    build = subprocess.run(args, cwd=repo, env=env, stdout=subprocess.PIPE, text=True, check=True)
    emitter = library = None
    for line in build.stdout.splitlines():
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        if msg["target"]["name"] == "rustia-emit-corpus":
            emitter = Path(msg["executable"])
        if msg["target"]["name"] == "rustia_conformance":
            library = next(Path(f) for f in msg["filenames"] if f.endswith(".rlib"))
    if emitter is None or library is None:
        raise RuntimeError("Cargo did not report the expected runner and library artifacts")
    return emitter, library, env


# This program has straight-line bytecode; each named operation runs once per VM.
HOST_OPCODES = ("CallExtension", "TableMaxN", "TableFind", "CheckMethod", "Halt")


def expected_statuses(rows, phases):
    statuses = {row[0]: "pass" for row in rows if row[4] == "luau-0.709"}
    errors = {row[0] for row in rows if row[4] == "luau-0.709" and row[5].startswith("error_contains:")}
    labels = {"frontend": "expected-compile-rejection", "runtime": "expected-runtime-error"}
    seen = set()
    for line in phases.decode().splitlines():
        if not line or line.startswith("#"):
            continue
        case, phase = line.split("\t")
        if phase not in labels or case not in errors or case in seen:
            raise ValueError(f"invalid or duplicate expected error phase: {line}")
        statuses[case] = labels[phase]
        seen.add(case)
    if seen != errors:
        raise ValueError(f"missing expected error phases: {sorted(errors - seen)}")
    return statuses


def control_receipt(fields, mode, index, shards):
    if len(fields) != 8 or fields[:4] != ["control", mode, f"{index}/{shards}", "host-opcodes"]:
        raise ValueError(f"invalid host opcode control receipt: {fields!r}")
    receipt = {"shard": index}
    for lane, field in zip(("interpreter", "generated"), fields[4:6]):
        label, census = field.split("=", 1)
        hits = [item.split(":") for item in census.split(",")]
        if label != lane or [op for op, _ in hits] != list(HOST_OPCODES) or any(n != "1" for _, n in hits):
            raise ValueError(f"invalid {lane} opcode counts: {field}")
        receipt[lane] = {op: int(n) for op, n in hits}
    if fields[6:] != ["strict-fallback=rejected", "omitted-uncalled=rejected"]:
        raise ValueError(f"invalid strict negative controls: {fields[6:]!r}")
    receipt.update(strict_fallback="rejected", omitted_uncalled_prototype="rejected")
    return receipt


def case_evidence(status, metadata):
    if status == "expected-compile-rejection":
        if metadata:
            raise ValueError("frontend rejection includes execution evidence")
        return 0, 0, 0
    items = dict(field.split("=", 1) for field in metadata)
    required = {"expected-paths", "executed-paths", "installed", "executed", "runtime-supplied"}
    if len(metadata) != len(required) or items.keys() != required:
        raise ValueError("missing, duplicate or unexpected execution evidence")
    installed, executed, dynamic = (int(items[k]) for k in ("installed", "executed", "runtime-supplied"))
    paths = items["executed-paths"].split(",")
    if (items["executed-paths"] != items["expected-paths"] or "main" not in paths
            or len(set(paths)) != len(paths) or len(paths) != executed or not 1 <= executed <= installed
            or any(p != "main" and not (p.isascii() and p.isdecimal() and int(p) < installed - 1) for p in paths)
            or dynamic < 0):
        raise ValueError("inconsistent body entry evidence")
    return installed, executed, dynamic


def checkout_identity(repo):
    commit, tree = subprocess.check_output(
        ["git", "rev-parse", "HEAD", "HEAD^{tree}"], cwd=repo, text=True).splitlines()
    dirty = subprocess.check_output(["git", "status", "--porcelain"], cwd=repo, text=True)
    return {"commit": commit, "tree": tree, "dirty": bool(dirty)}


def summarize(repo, scratch, modes, ids, shards, selected, profile, checkout, shards_succeeded):
    manifest = (repo / "conformance/MANIFEST.tsv").read_bytes()
    all_rows = [line.split("\t") for line in manifest.decode().splitlines() if line and not line.startswith("#")]
    phases = (repo / "conformance/compiled-error-phases.tsv").read_bytes()
    statuses = expected_statuses(all_rows, phases)
    report = {
        "profile": profile, "checkout": checkout, "shards_succeeded": shards_succeeded,
        "manifest_sha256": hashlib.sha256(manifest).hexdigest(),
        "manifest_rows": len(all_rows),
        "error_phases_sha256": hashlib.sha256(phases).hexdigest(),
        "by_oracle": dict(Counter(row[4] for row in all_rows)),
        "shards": shards, "indexes": list(ids), "modes": {},
    }
    accepted = shards_succeeded
    for mode in modes:
        expected = {row[0]: i % shards for i, row in enumerate(all_rows)
                    if i % shards in ids and row[4] == "luau-0.709" and (not selected or row[0] in selected)}
        observed = {}
        reported_ids = set()
        counts = Counter()
        installed = entered = dynamic = 0
        controls = []
        problems = []
        for index in ids:
            need_control = index == 0 and not selected
            control_rows = 0
            for line in (scratch / f"{mode}-{index}-of-{shards}.log").read_text(errors="replace").splitlines():
                fields = line.split("\t")
                if fields[0] not in ("control", "case", "FAIL"):
                    continue
                try:
                    if fields[0] == "control":
                        control_rows += 1
                        if not need_control or control_rows > 1:
                            raise ValueError("unexpected or duplicate host opcode control")
                        controls.append(control_receipt(fields, mode, index, shards))
                        continue
                    _, recorded_mode, case, status, *metadata = fields
                    duplicate = case in reported_ids
                    reported_ids.add(case)
                    if recorded_mode != mode or expected.get(case) != index or duplicate:
                        raise ValueError("unexpected, duplicate or mislabelled case")
                    if fields[0] == "FAIL":
                        observed[case] = "failed"
                    else:
                        if status != statuses[case]:
                            raise ValueError(f"expected status {statuses[case]}, observed {status}")
                        ninstalled, nexecuted, ndynamic = case_evidence(status, metadata)
                        observed[case] = status
                        installed += ninstalled
                        entered += nexecuted
                        dynamic += ndynamic > 0
                    counts[observed[case]] += 1
                except ValueError as error:
                    problems.append(f"shard {index}: {error}: {line}")
            if need_control and control_rows != 1:
                problems.append(f"shard {index}: expected one host opcode control, saw {control_rows}")
        missing = sorted(expected.keys() - observed.keys())
        unexpected = sorted(reported_ids - expected.keys())
        if missing or unexpected or counts["failed"] or problems:
            accepted = False
        report["modes"][mode] = {"expected": len(expected), "observed": len(reported_ids),
                                 "expected_results": dict(Counter(statuses[case] for case in expected)),
                                 "results": dict(counts),
                                 "missing": missing, "unexpected": unexpected, "errors": problems,
                                 "host_opcode_control_required": 0 in ids and not bool(selected),
                                 "host_opcode_controls": controls,
                                 "installed_guest_bodies_in_passed_cases": installed,
                                 "entered_guest_bodies_in_passed_cases": entered,
                                 "passed_cases_with_runtime_source": dynamic}
    report["accepted"] = accepted
    (scratch / "summary.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", type=Path, help="defaults to compiled-corpus under CARGO_TARGET_DIR")
    parser.add_argument("--profile", choices=["canonical", "release"], default="canonical", help="release uses the upstream harness without its limited-stack flag")
    parser.add_argument("--shards", type=int, default=64)
    parser.add_argument("--shard", type=int, action="append")
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--mode", choices=["default", "reachability-exact"], action="append")
    parser.add_argument("--case", action="append", help="run this manifest ID in its automatically resolved shard")
    args = parser.parse_args()
    ids = args.shard if args.shard is not None else range(args.shards)
    if args.jobs < 1 or args.shards < 1 or any(i < 0 or i >= args.shards for i in ids):
        parser.error("invalid shard or job count")
    if len(set(ids)) != len(ids) or (args.mode and len(set(args.mode)) != len(args.mode)):
        parser.error("shard indexes and optimizer modes may be selected only once")
    repo = Path(__file__).resolve().parents[1]
    by_shard = defaultdict(list)
    if args.case:
        rows = [line.split("\t") for line in (repo / "conformance/MANIFEST.tsv").read_text().splitlines()
                if line and not line.startswith("#")]
        requested = set(args.case)
        for i, row in enumerate(rows):
            if row[4] == "luau-0.709" and row[0] in requested and i % args.shards in ids:
                by_shard[i % args.shards].append(row[0])
                requested.remove(row[0])
        if requested:
            parser.error(f"unknown or out-of-scope Luau fixture(s): {sorted(requested)}")
        ids = sorted(by_shard)
    scratch = (args.scratch or Path(os.environ.get("CARGO_TARGET_DIR", repo / "target"))
               / "compiled-corpus" / args.profile).resolve()
    scratch.mkdir(parents=True, exist_ok=True)
    checkout = checkout_identity(repo)
    emitter, library, env = cargo_tools(repo, scratch, args.profile)
    deps = emitter.parent / "deps"
    codegen = ["-Copt-level=2"] if args.profile == "release" else []

    def run(job):
        mode, index = job
        label = f"{mode}-{index}-of-{args.shards}"
        log = scratch / (label + ".log")
        with tempfile.TemporaryDirectory(prefix=label + "-", dir=scratch) as tmp, log.open("w") as output:
            directory = Path(tmp)
            binary = directory / ("run.exe" if os.name == "nt" else "run")
            commands = [
                [emitter, repo, directory, mode, str(index), str(args.shards)],
                [env.get("RUSTC", "rustc"), "--edition=2021", "--crate-name", "compiled_shard",
                 directory / "shard.rs", "--extern", f"rustia_conformance={library}", "-L",
                 f"dependency={deps}", "-Cdebuginfo=0", *codegen, "-o", binary],
            ]
            if args.case:
                commands.extend([binary, repo, name] for name in by_shard[index])
            else:
                commands.append([binary, repo])
            for command in commands:
                result = subprocess.run(command, cwd=repo, env=env, stdout=output, stderr=subprocess.STDOUT)
                if result.returncode:
                    output.flush()
                    lines = log.read_text(errors="replace").splitlines()
                    diagnostics = [line for line in lines if line.startswith("FAIL\t")]
                    print(f"FAIL {label}: {log}\n" + "\n".join(diagnostics or lines[-8:]), file=sys.stderr, flush=True)
                    return False
        print(f"PASS {label}", flush=True)
        return True

    modes = args.mode or ["default", "reachability-exact"]
    jobs = ((mode, index) for mode in modes for index in ids)
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
        results = list(pool.map(run, jobs))
    if checkout_identity(repo) != checkout:
        raise RuntimeError("checkout changed while the corpus was running")
    report = summarize(repo, scratch, modes, ids, args.shards, args.case, args.profile, checkout, all(results))
    print("compiled-corpus-summary " + json.dumps(report, sort_keys=True, separators=(",", ":")), flush=True)
    print(f"Coverage report: {scratch / 'summary.json'}", flush=True)
    return 0 if report["accepted"] else 1


if __name__ == "__main__":
    sys.exit(main())
