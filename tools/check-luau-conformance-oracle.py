#!/usr/bin/env python3
"""Verify Luau 0.709's C++ runtime fixtures against their vendored bytes and provenance."""
import argparse
from collections import Counter, defaultdict
from functools import lru_cache
from hashlib import sha256
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET

REPO = Path(__file__).resolve().parents[1]
CORPUS = REPO / "conformance"
UPSTREAM = CORPUS / "upstream/luau-0.709"
FILTER = "--run_test=Conformance/"
NATIVE_ONLY = {"Native", "NativeTypeAnnotations"}


def rows(path):
    for line in path.read_text().splitlines():
        if line and not line.startswith("#"):
            yield line.split("\t")


@lru_cache(maxsize=None)
def source_bytes(path):
    return path.read_bytes()


def execute(binary, arguments):
    result = subprocess.run(
        [binary, *arguments, "--reporters=xml", "--success=true", "--no-path-filenames=true"],
        check=True, stdout=subprocess.PIPE,
    )
    root = ET.fromstring(result.stdout)
    suite = root.find("TestSuite[@name='Conformance']")
    totals = root.find("OverallResultsTestCases")
    if suite is None or totals is None or int(totals.get("successes", 0)) == 0:
        raise ValueError(f"no official C++ test was selected by {arguments}")
    cases = set()
    completions = defaultdict(Counter)
    for case in suite.findall("TestCase"):
        if case.get("skipped") == "true":
            continue
        name = case.attrib["name"]
        cases.add(name)
        # The pinned harness checks this result only after the script has finished
        # and all fixture-specific host resumptions have run.
        for expression in case.iter("Expression"):
            if (expression.get("filename"), expression.get("line"), expression.get("success"),
                    (expression.findtext("Expanded") or "").strip()) != (
                    "Conformance.test.cpp", "408", "true", "OK == OK"):
                continue
            info = [Path(i.text.strip()) for i in expression.findall("Info")
                    if i.text and i.text.strip().endswith(".luau")]
            if len(info) != 1:
                raise ValueError(f"{name} lost the source path at the upstream OK check")
            actual = info[0]
            vendored = UPSTREAM / "tests/conformance" / actual.name
            if source_bytes(actual) != source_bytes(vendored):
                raise ValueError(f"{actual.name} differs from the vendored source")
            runner = actual.parent.parent / "Conformance.test.cpp"
            if source_bytes(runner) != source_bytes(UPSTREAM / "tests/Conformance.test.cpp"):
                raise ValueError("the upstream C++ fixture harness differs from the pinned copy")
            completions[actual.name][name] += 1
    if not completions:
        raise ValueError(f"no whole upstream script returned OK for {arguments}")
    return cases, completions


def summarize(counts):
    return ",".join(f"{name}:{n}" for name, n in sorted(counts.items())) or "-"


def verify(binary):
    whole = list(rows(UPSTREAM / "PROVENANCE.tsv"))
    reduced = list(rows(CORPUS / "fixtures/upstream-luau-0.709/PROVENANCE.tsv"))
    stored = {Path(path).name: expectation for _, _, _, _, _, expectation, path
              in rows(CORPUS / "MANIFEST.tsv") if path.startswith("conformance/upstream/luau-0.709/")}
    flags = ["--fflags=false"]
    _, interpreted = execute(binary, [*flags, "--run_test=Conformance"])
    _, codegen = execute(binary, [*flags, "--codegen", "--run_test=Conformance"])
    if len(whole) != 49 or set(codegen) != set(stored) or len(stored) != len(whole):
        raise ValueError("the codegen suite did not complete all 49 distinct vendored scripts")
    official = {}
    for row in whole:
        prefix, separator, case = row[6].partition(FILTER)
        if not separator or not case.isalnum() or not prefix.startswith("<build>/Luau.Conformance "):
            raise ValueError(f"missing exact official case for {row[2]}")
        official[Path(row[2]).name] = case
    if set(official) != set(stored):
        raise ValueError("the official and Rustia manifests identify different whole scripts")
    missing = {script for script, case in official.items() if case in NATIVE_ONLY}
    if set(interpreted) != set(codegen) - missing:
        raise ValueError("unexpected missing scripts in the upstream interpreter suite")

    checked = set()
    for _, _, sources, _, _, _, command in whole + reduced:
        if not command.startswith("<build>/Luau.Conformance "):
            continue
        scripts = {Path(s.strip()).name for s in sources.split(",") if s.strip().endswith(".luau")}
        args = command.split()[1:]
        cases = [official[Path(s.strip()).name] for s in sources.split(",") if s.strip().endswith(".luau")]
        native = any(c in NATIVE_ONLY for c in cases)
        expected = [*flags, *(["--codegen"] if native else []), FILTER + ",".join(cases)]
        if not scripts or args != expected:
            raise ValueError(f"incorrect official filter or flags for {sources}: {command}")
        if command in checked:
            continue
        observed, completed = execute(binary, args)
        if observed != set(cases) or set(completed) != scripts:
            raise ValueError(f"wrong cases or scripts for {command}: {observed}, {set(completed)}")
        suite = codegen if native else interpreted
        for script in scripts:
            expected_runs = {c: n for c, n in suite[script].items() if c in observed}
            if completed[script] != expected_runs:
                raise ValueError(f"incomplete upstream subcase execution for {script}")
        checked.add(command)

    output = ["# script\tsha256\trustia_expectation\tofficial_case\tinterpreter_OK_by_case\tcodegen_mode_OK_by_case"]
    for name in sorted(stored):
        digest = sha256(source_bytes(UPSTREAM / "tests/conformance" / name)).hexdigest()
        output.append("\t".join([name, digest, stored[name], official[name],
                                 summarize(interpreted[name]), summarize(codegen[name])]))
    return "\n".join(output) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="release Luau.Conformance built from pinned 0.709")
    parser.add_argument("--write", action="store_true", help="replace the checked-in execution receipt")
    args = parser.parse_args()
    receipt = UPSTREAM / "oracle-results.tsv"
    output = verify(args.binary.resolve())
    if args.write:
        receipt.write_text(output)
    elif receipt.read_text() != output:
        raise SystemExit("official oracle execution differs from oracle-results.tsv")
    print("Verified all 49 official scripts, their selected C++ cases and stored Rustia expectations.")


if __name__ == "__main__":
    main()
