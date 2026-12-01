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


def summarize(repo, scratch, modes, ids, shards, selected, profile):
    manifest = (repo / "conformance/MANIFEST.tsv").read_bytes()
    all_rows = [line.split("\t") for line in manifest.decode().splitlines() if line and not line.startswith("#")]
    report = {
        "profile": profile,
        "manifest_sha256": hashlib.sha256(manifest).hexdigest(),
        "manifest_rows": len(all_rows),
        "by_oracle": dict(Counter(row[4] for row in all_rows)),
        "shards": shards, "indexes": list(ids), "modes": {},
    }
    accepted = True
    for mode in modes:
        expected = {row[0] for i, row in enumerate(all_rows)
                    if i % shards in ids and row[4] == "luau-0.709" and (not selected or row[0] in selected)}
        observed = {}
        counts = Counter()
        installed = entered = dynamic = 0
        for index in ids:
            for line in (scratch / f"{mode}-{index}-of-{shards}.log").read_text(errors="replace").splitlines():
                fields = line.split("\t")
                if fields[0] not in ("case", "FAIL") or len(fields) < 4:
                    continue
                _, recorded_mode, case, status, *metadata = fields
                if recorded_mode != mode or case in observed:
                    raise RuntimeError(f"duplicate or mislabelled result {line}")
                observed[case] = status if fields[0] == "case" else "failed"
                counts[observed[case]] += 1
                items = dict(item.split("=", 1) for item in metadata if "=" in item)
                installed += int(items.get("installed", 0))
                entered += int(items.get("executed", 0))
                dynamic += int(items.get("runtime-supplied", 0)) > 0
        missing = sorted(expected - observed.keys())
        unexpected = sorted(observed.keys() - expected)
        if missing or unexpected or counts["failed"]:
            accepted = False
        report["modes"][mode] = {"expected": len(expected), "results": dict(counts),
                                 "missing": missing, "unexpected": unexpected,
                                 "installed_guest_bodies_in_passed_cases": installed,
                                 "entered_guest_bodies_in_passed_cases": entered,
                                 "passed_cases_with_runtime_source": dynamic}
    (scratch / "summary.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    return accepted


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
    complete = summarize(repo, scratch, modes, ids, args.shards, args.case, args.profile)
    print(f"Coverage report: {scratch / 'summary.json'}", flush=True)
    return 0 if all(results) and complete else 1


if __name__ == "__main__":
    sys.exit(main())
