"""Run both source-free game builds as iOS apps on the specified booted simulator."""

import argparse
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import uuid


def simctl(*args, capture=False):
    return subprocess.run(
        ["xcrun", "simctl", *args], check=True, text=True, capture_output=capture, timeout=120
    )


def run(device, package):
    identifier = f"org.rustia.offlinematch.test{uuid.uuid4().hex}"
    expected = {
        "stock": "ranked=6,14 hits=[6, 8] casual=3,7 hits=[3, 4]",
        "rebuilt": "ranked=9,21 hits=[9, 12] casual=3,7 hits=[3, 4]",
    }
    with tempfile.TemporaryDirectory(prefix="rustia-match-app-") as scratch:
        app = Path(scratch) / "OfflineMatch.app"
        app.mkdir()
        info = {
            "CFBundleIdentifier": identifier, "CFBundleName": "OfflineMatch",
            "CFBundleExecutable": "match", "CFBundlePackageType": "APPL",
            "CFBundleVersion": "1", "CFBundleShortVersionString": "1.0",
            "CFBundleSupportedPlatforms": ["iPhoneSimulator"],
            "LSRequiresIPhoneOS": True, "UIDeviceFamily": [1, 2],
            "MinimumOSVersion": "16.0",
        }
        (app / "Info.plist").write_bytes(plistlib.dumps(info))
        for version, witness in expected.items():
            inputs = list((package / version).iterdir())
            if len(inputs) != 1 or inputs[0].name != "rustia-offline-match":
                raise ValueError(f"unexpected package inputs for {version}")
            shutil.copy2(inputs[0], app / "match")
            subprocess.run(["codesign", "--force", "--sign", "-", str(app)], check=True)
            simctl("install", device, str(app))
            try:
                installed = simctl("get_app_container", device, identifier, "app", capture=True)
                if list(Path(installed.stdout.strip()).rglob("*.luau")):
                    raise ValueError("installed app contains Luau sources")
                result = simctl("launch", "--console", device, identifier, capture=True)
                if witness not in result.stdout.splitlines():
                    raise RuntimeError(f"{version} produced {result.stdout!r} {result.stderr!r}")
                print("iOS Simulator", version, witness)
            finally:
                simctl("uninstall", device, identifier)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("device", help="identifier of an already booted simulator")
    parser.add_argument("package", type=Path)
    args = parser.parse_args()
    run(args.device, args.package)
