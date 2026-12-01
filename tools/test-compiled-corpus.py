#!/usr/bin/env python3
"""Regression tests for the compiled-corpus driver's acceptance of shard receipts."""
from pathlib import Path
import runpy
import tempfile
import unittest

summarize = runpy.run_path(str(Path(__file__).with_name("check-compiled-corpus.py")))["summarize"]
CHECKOUT = {"commit": "fixture-commit", "tree": "fixture-tree", "dirty": False}
CENSUS = "CallExtension:1,TableMaxN:1,TableFind:1,CheckMethod:1,Halt:1"
BODY = "expected-paths=main\texecuted-paths=main\tinstalled=1\texecuted=1\truntime-supplied=0"


class ShardReceipts(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        data = self.root / "conformance"
        data.mkdir()
        (data / "MANIFEST.tsv").write_text(
            "valid\tstdlib\tref\tReproducibleStandard\tluau-0.709\terror_contains:argument\tvalid.luau\n"
            "invalid\tsyntax\tref\tDeterministicSim\tluau-0.709\terror_contains:syntax\tinvalid.luau\n"
        )
        (data / "compiled-error-phases.tsv").write_text("valid\truntime\ninvalid\tfrontend\n")

    def record(self, mode, index, lines):
        (self.root / f"{mode}-{index}-of-2.log").write_text("\n".join(lines) + "\n")

    def test_shards_require_their_exact_controls_and_error_phases(self):
        for profile in ("canonical", "release"):
            for mode in ("default", "reachability-exact"):
                control = f"control\t{mode}\t0/2\thost-opcodes\tinterpreter={CENSUS}\tgenerated={CENSUS}\tstrict-fallback=rejected\tomitted-uncalled=rejected"
                runtime = f"case\t{mode}\tvalid\texpected-runtime-error\t{BODY}"
                rejection = f"case\t{mode}\tinvalid\texpected-compile-rejection"
                for name, zero, one in [
                    ("valid witnesses", [control, runtime], [rejection]),
                    ("removed control", [runtime], [rejection]),
                    ("duplicate control", [control, control, runtime], [rejection]),
                    ("moved control", [runtime], [control, rejection]),
                    ("wrong shard label", [control.replace("0/2", "1/2"), runtime], [rejection]),
                    ("wrong optimizer", [control.replace(mode, "other"), runtime], [rejection]),
                    ("missing generated Halt", [control.replace(",Halt:1\tstrict", "\tstrict"), runtime], [rejection]),
                    ("no fallback outcome", [control.replace("\tstrict-fallback=rejected", ""), runtime], [rejection]),
                    ("no omission outcome", [control.removesuffix("\tomitted-uncalled=rejected"), runtime], [rejection]),
                    ("wrong count", [control.replace("CheckMethod:1", "CheckMethod:0"), runtime], [rejection]),
                    ("label without evidence", ["control\thost-opcodes", runtime], [rejection]),
                    ("runtime became frontend", [control, f"case\t{mode}\tvalid\texpected-compile-rejection"], [rejection]),
                    ("runtime lost its entries", [control, runtime.removesuffix("\t" + BODY)], [rejection]),
                    ("frontend became runtime", [control, runtime], [f"case\t{mode}\tinvalid\texpected-runtime-error\t{BODY}"]),
                ]:
                    with self.subTest(profile=profile, mode=mode, mutation=name):
                        self.record(mode, 0, zero)
                        self.record(mode, 1, one)
                        summary = summarize(self.root, self.root, [mode], [0, 1], 2, None, profile, CHECKOUT, True)
                        self.assertEqual(summary["accepted"], name == "valid witnesses")
                        self.assertEqual(summary["checkout"], CHECKOUT)
                        report = summary["modes"][mode]
                        if summary["accepted"]:
                            self.assertEqual(report["observed"], report["expected"])
                            self.assertEqual(report["results"], report["expected_results"])
                            self.assertEqual(report["entered_guest_bodies_in_passed_cases"], 1)
                            self.assertEqual(report["host_opcode_controls"][0]["generated"]["Halt"], 1)
                        else:
                            self.assertTrue(report["errors"])
                self.record(mode, 0, [control, runtime])
                self.record(mode, 1, [rejection])
                failed_process = summarize(self.root, self.root, [mode], [0, 1], 2, None, profile, CHECKOUT, False)
                self.assertFalse(failed_process["accepted"])
                self.assertFalse(failed_process["shards_succeeded"])
                # Individual fixture replays check their own manifest phase without the host control.
                self.record(mode, 0, [runtime])
                self.assertTrue(summarize(self.root, self.root, [mode], [0], 2, ["valid"], profile, CHECKOUT, True)["accepted"])
                self.record(mode, 0, [runtime, control])
                self.assertFalse(summarize(self.root, self.root, [mode], [0], 2, ["valid"], profile, CHECKOUT, True)["accepted"])


if __name__ == "__main__":
    unittest.main()
