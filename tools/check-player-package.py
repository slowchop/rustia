#!/usr/bin/env python3
"""Build the desktop game and verify the copied executables offline."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import socket
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "demos/gameplay-aot/Cargo.toml"
FEATURES = "player-jit,aot-evidence"
HOSTS = {
    "aarch64-apple-darwin": ("Darwin", "arm64", "macos aarch64"),
    "x86_64-unknown-linux-gnu": ("Linux", "x86_64", "linux x86_64"),
}
RECEIPT = (
    "interpreted=20 sleeping=10 compiled=20 edited_score=80 stock_score=50 "
    "listeners=1,1 stale=rejected retired_bytes=0"
)


def build(target, target_dir):
    common = ["--locked", "--release", "--manifest-path", MANIFEST,
              "--target", target, "--target-dir", target_dir, "--features", FEATURES]
    subprocess.run(["cargo", "build", *common, "--bin", "rustia-player-live"], check=True)
    result = subprocess.run(
        ["cargo", "test", *common, "--test", "live_edit_effects", "--no-run",
         "--message-format=json"], check=True, text=True, stdout=subprocess.PIPE,
    )
    runners = []
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if (record.get("reason") == "compiler-artifact"
                and record["target"]["name"] == "live_edit_effects"
                and record.get("executable")):
            runners.append(Path(record["executable"]))
    if len(runners) != 1:
        raise RuntimeError("expected one compiled attack acceptance executable")
    return target_dir / target / "release/rustia-player-live", runners[0]


def linux_libraries(executable, package):
    info = subprocess.check_output(["ldd", executable], text=True)
    for line in info.splitlines():
        entry = line.split("=>", 1)[-1].strip()
        if entry.startswith("not found"):
            raise RuntimeError(f"unresolved shared library: {line.strip()}")
        if not entry.startswith("/"):
            continue
        library = Path(entry.split(" (0x", 1)[0].strip())
        destination = package / library.relative_to("/")
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(library, destination)


def command(system, package, name, args):
    if system == "Darwin":
        executable = package / name
        policy = (
            "(version 1) (allow default) (deny network*) (deny process-exec) "
            f"(allow process-exec (literal {json.dumps(str(executable))})) "
            f"(deny file-read* (subpath {json.dumps(str(ROOT))}))"
        )
        return ["/usr/bin/sandbox-exec", "-p", policy, executable, *args]
    tools = [shutil.which(name) for name in ("sudo", "unshare", "env", "chroot")]
    if any(tool is None for tool in tools):
        raise RuntimeError("Linux acceptance requires sudo, unshare, env and chroot")
    sudo, unshare, env, chroot = tools
    return [sudo, "-n", unshare, "--net", env, "-i", "PATH=/unavailable", "HOME=/data",
            chroot, f"--userspec={os.getuid()}:{os.getgid()}", package, f"/{name}", *args]


def run(system, package, name, args):
    output = subprocess.check_output(
        command(system, package, name, args), cwd=package / "data", timeout=30,
        env={"PATH": "/unavailable", "HOME": str(package / "data")}, text=True,
    )
    print(output, end="")
    return output


def verify(system, label, copies, scratch):
    game, attack_tests = copies
    with tempfile.TemporaryDirectory(prefix="rustia-player-package-", dir=scratch) as folder:
        package = Path(folder).resolve()
        if package.is_relative_to(ROOT):
            raise RuntimeError("put the install scratch directory outside the source checkout")
        (package / "data").mkdir()
        for source, name in ((game, "game"), (attack_tests, "attack-tests")):
            destination = package / name
            shutil.copy2(source, destination)
            if system == "Linux":
                linux_libraries(destination, package)
            with destination.open("rb") as handle:
                digest = hashlib.sha256()
                for chunk in iter(lambda: handle.read(1024 * 1024), b""):
                    digest.update(chunk)
                print(f"{name} sha256={digest.hexdigest()}")

        with socket.create_server(("127.0.0.1", 0)) as listener:
            address = listener.getsockname()
            with socket.create_connection(address, timeout=1):
                control, _ = listener.accept()
                control.close()
            mods = str(package / "data/mods") if system == "Darwin" else "/data/mods"
            output = run(system, package, "game", [mods, f"{address[0]}:{address[1]}"])
            assert output.splitlines() == ["network probe blocked", f"{label}: {RECEIPT}"]

        for test in (
            "interpreted_partial_failure",
            "compiled_partial_failure",
            "compiled_suspended_attack_finishes_its_original_revision",
        ):
            output = run(system, package, "attack-tests", [test, "--exact"])
            assert f"test {test} ... ok" in output
            assert "test result: ok. 1 passed; 0 failed" in output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=HOSTS, required=True)
    args = parser.parse_args()
    system, machine, label = HOSTS[args.target]
    if (platform.system(), platform.machine()) != (system, machine):
        raise RuntimeError(f"requires native {system} {machine}")
    if system == "Darwin" and subprocess.run(
        ["/usr/sbin/sysctl", "-in", "sysctl.proc_translated"],
        capture_output=True, text=True, check=False,
    ).stdout.strip() == "1":
        raise RuntimeError("translated execution is outside the acceptance matrix")
    if subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT, text=True).strip():
        raise RuntimeError("packaged acceptance requires a clean checkout")
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    scratch = os.environ.get("RUSTIA_PACKAGE_SCRATCH", os.environ.get("RUNNER_TEMP"))
    print("revision=" + subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip())
    verify(system, label, build(args.target, target_dir), scratch)


if __name__ == "__main__":
    main()
