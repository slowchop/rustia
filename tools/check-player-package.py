#!/usr/bin/env python3
"""Build the desktop game and verify the copied executables offline."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import shutil
import socket
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parent.parent
MANIFEST = ROOT / "demos/gameplay-aot/Cargo.toml"
FEATURES = "player-jit,aot-evidence"
HARDENED_JIT_ENTITLEMENTS = {
    "com.apple.security.cs.allow-jit": True,
    "com.apple.security.cs.jit-write-allowlist": True,
}
HOSTS = {
    "aarch64-apple-darwin": ("Darwin", "arm64", "macos aarch64"),
    "x86_64-apple-darwin": ("Darwin", "x86_64", "macos x86_64"),
    "x86_64-unknown-linux-gnu": ("Linux", "x86_64", "linux x86_64"),
}
RECEIPT = (
    "interpreted=20 sleeping=10 compiled=20 edited_score=80 stock_score=50 "
    "listeners=1,1 stale=rejected retired_bytes=0"
)


def build(target, target_dir, hardened):
    features = FEATURES + ",macos-hardened-jit" if hardened else FEATURES
    common = ["--locked", "--release", "--manifest-path", MANIFEST,
              "--target", target, "--target-dir", target_dir, "--features", features]
    subprocess.run(["cargo", "build", *common, "--bin", "rustia-player-live"], check=True)
    runner = test_executable("live_edit_effects", *common, "--test", "live_edit_effects")
    return target_dir / target / "release/rustia-player-live", runner


def test_executable(target_name, *cargo_arguments):
    result = subprocess.run(
        ["cargo", "test", *cargo_arguments, "--no-run", "--message-format=json"],
        cwd=ROOT, check=True, text=True, stdout=subprocess.PIPE,
    )
    runners = []
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if (record.get("reason") == "compiler-artifact"
                and record["target"]["name"] == target_name
                and record.get("executable")):
            runners.append(Path(record["executable"]))
    if len(runners) != 1:
        raise RuntimeError(f"expected one compiled {target_name} test executable")
    return runners[0]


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


def sign_hardened(executable, entitlements):
    command = ["/usr/bin/codesign", "--force", "--sign", "-", "--options", "runtime"]
    if entitlements:
        with tempfile.NamedTemporaryFile(dir=executable.parent) as plist:
            plistlib.dump(entitlements, plist)
            plist.flush()
            subprocess.run([*command, "--entitlements", plist.name, executable], check=True)
    else:
        subprocess.run([*command, executable], check=True)
    subprocess.run(["/usr/bin/codesign", "--verify", "--strict", executable], check=True)


def verify_hardened_denial(system, package, game, address):
    for name, entitlements in (
        ("no-jit-entitlement", {}),
        ("no-jit-write-allowlist", {"com.apple.security.cs.allow-jit": True}),
    ):
        executable = package / name
        shutil.copy2(game, executable)
        sign_hardened(executable, entitlements)
        result = subprocess.run(
            command(system, package, name, [str(package / "data" / name), address]),
            cwd=package / "data", env={"PATH": "/unavailable", "HOME": str(package / "data")},
            text=True, capture_output=True, timeout=30,
        )
        if (result.returncode != 1 or result.stdout.strip() != "network probe blocked"
                or "macOS Hardened Runtime JIT arena is unavailable" not in result.stderr):
            raise RuntimeError(f"{name} did not return the closed JIT error: {result}")
        print(f"{name}: native publication rejected")


def verify(system, label, copies, scratch, entitlements):
    game, attack_tests = copies
    with tempfile.TemporaryDirectory(prefix="rustia-player-package-", dir=scratch) as folder:
        package = Path(folder).resolve()
        if package.is_relative_to(ROOT):
            raise RuntimeError("put the install scratch directory outside the source checkout")
        (package / "data").mkdir()
        for source, name in ((game, "game"), (attack_tests, "attack-tests")):
            destination = package / name
            shutil.copy2(source, destination)
            if entitlements is not None:
                sign_hardened(destination, entitlements)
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
            probe = f"{address[0]}:{address[1]}"
            if entitlements:
                verify_hardened_denial(system, package, game, probe)
            output = run(system, package, "game", [mods, probe])
            assert output.splitlines() == ["network probe blocked", f"{label}: {RECEIPT}"]

        for test in ("interpreted_partial_failure", "compiled_partial_failure"):
            output = run(system, package, "attack-tests", [test, "--exact"])
            assert f"test {test} ... ok" in output
            assert "test result: ok. 1 passed; 0 failed" in output


def verify_hardened_corpus(target, target_dir, scratch, entitlements):
    features = ["--features", "macos-hardened-jit"] if entitlements else []
    runner = test_executable(
        "rustia_player_jit", "--locked", "--release", "-p", "rustia-player-jit",
        *features, "--target", target, "--target-dir", target_dir, "--lib",
    )
    with tempfile.TemporaryDirectory(prefix="rustia-hardened-corpus-", dir=scratch) as folder:
        package = Path(folder).resolve()
        if package.is_relative_to(ROOT):
            raise RuntimeError("put the corpus scratch directory outside the source checkout")
        signed = package / "strict-corpus"
        shutil.copy2(runner, signed)
        sign_hardened(signed, entitlements)
        with signed.open("rb") as executable:
            digest = hashlib.sha256(executable.read()).hexdigest()
        print("strict-corpus sha256=" + digest)
        policy = (
            "(version 1) (allow default) (deny network*) (deny process-exec) "
            f"(allow process-exec (literal {json.dumps(str(signed))}))"
        )
        for mode in ("default", "reachability-exact"):
            output = subprocess.check_output(
                ["/usr/bin/sandbox-exec", "-p", policy, signed, "strict_runtime_corpus",
                 "--ignored", "--nocapture"],
                cwd=package, timeout=1600, text=True,
                env={
                    "PATH": "/unavailable",
                    "HOME": str(package),
                    "RUSTIA_JIT_CORPUS_ROOT": str(ROOT),
                    "RUSTIA_JIT_CORPUS_MODE": mode,
                },
            )
            print(output, end="")
            assert (f"native {mode}: 718 runtime passes, 1 expected frontend rejections, 0 failures"
                    in output.splitlines())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=HOSTS, required=True)
    signing = parser.add_mutually_exclusive_group()
    signing.add_argument("--macos-hardened-jit", action="store_true")
    signing.add_argument("--intel-hardened-signing", action="store_true")
    parser.add_argument("--strict-corpus", action="store_true")
    args = parser.parse_args()
    if args.strict_corpus and not (args.macos_hardened_jit or args.intel_hardened_signing):
        parser.error("--strict-corpus requires a hardened signing mode")
    system, machine, label = HOSTS[args.target]
    if args.macos_hardened_jit and system != "Darwin":
        parser.error("--macos-hardened-jit requires a macOS target")
    if args.intel_hardened_signing and args.target != "x86_64-apple-darwin":
        parser.error("--intel-hardened-signing requires the native Intel macOS target")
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
    copies = build(args.target, target_dir, args.macos_hardened_jit)
    entitlements = None
    if args.macos_hardened_jit:
        entitlements = HARDENED_JIT_ENTITLEMENTS
    elif args.intel_hardened_signing:
        entitlements = {}
    verify(system, label, copies, scratch, entitlements)
    if args.strict_corpus:
        verify_hardened_corpus(args.target, target_dir, scratch, entitlements)


if __name__ == "__main__":
    main()
