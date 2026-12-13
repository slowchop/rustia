#!/usr/bin/env python3
"""Package the existing native Android player and corpus tests in a development APK."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile


ANDROID_API = 35
MANIFEST = f"""<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="org.rustia.playerqualification">
  <uses-sdk android:minSdkVersion="{ANDROID_API}" android:targetSdkVersion="{ANDROID_API}" />
  <application android:label="Rustia Player Qualification" android:debuggable="true"
      android:extractNativeLibs="true">
    <activity android:name=".RustiaAndroidTestActivity" android:exported="true" />
  </application>
</manifest>
"""


def run(*command):
    subprocess.run(command, check=True, timeout=120)


def digest(stream):
    checksum = hashlib.sha256()
    for data in iter(lambda: stream.read(1024 * 1024), b""):
        checksum.update(data)
    return checksum.hexdigest()


def check_binary(path):
    with path.open("rb") as stream:
        header = stream.read(20)
    if header[:6] != b"\x7fELF\x02\x01" or header[16:20] != b"\x03\x00\xb7\x00":
        raise ValueError(f"{path.name} must be a position-independent Arm64 ELF")


def package(args):
    tools = args.sdk / "build-tools" / args.build_tools
    android_jar = args.sdk / f"platforms/android-{ANDROID_API}/android.jar"
    activity = Path(__file__).with_name("RustiaAndroidTestActivity.java")
    binaries = {"player": args.player, "effects": args.effects, "corpus": args.corpus}
    for path in binaries.values():
        check_binary(path)
    if args.output.suffix != ".apk" or args.output.exists():
        raise ValueError("output must be a new .apk file")
    with tempfile.TemporaryDirectory(prefix="rustia-player-apk-", dir=args.output.parent) as directory:
        work = Path(directory)
        manifest = work / "AndroidManifest.xml"
        manifest.write_text(MANIFEST, encoding="utf-8")
        classes = work / "classes"
        classes.mkdir()
        run("javac", "--release", "8", "-classpath", android_jar, "-d", classes, activity)
        # The manifest enforces the native minimum. This D8 supports API 34.
        run(tools / "d8", "--min-api", "34", "--lib", android_jar, "--output", work,
            *sorted(classes.rglob("*.class")))
        base, aligned, signed = [work / name for name in ("base.apk", "aligned.apk", "signed.apk")]
        run(tools / "aapt2", "link", "-I", android_jar, "--manifest", manifest, "-o", base)
        with zipfile.ZipFile(base, "a", zipfile.ZIP_DEFLATED) as archive:
            archive.write(work / "classes.dex", "classes.dex")
            for name, path in binaries.items():
                archive.write(path, f"lib/arm64-v8a/lib{name}.so")
        run(tools / "zipalign", "-f", "-P", "16", "4", base, aligned)
        key = work / "test.jks"
        run("keytool", "-genkeypair", "-keystore", key, "-alias", "test", "-storepass", "test-only",
            "-keypass", "test-only", "-keyalg", "RSA", "-validity", "2", "-dname",
            "CN=Rustia Player Qualification")
        run(tools / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:test-only",
            "--out", signed, aligned)
        run(tools / "apksigner", "verify", signed)
        with zipfile.ZipFile(signed) as archive:
            if any(name.endswith(".luau") for name in archive.namelist()):
                raise ValueError("player APK must be source-free")
            for name, path in binaries.items():
                with path.open("rb") as source, archive.open(f"lib/arm64-v8a/lib{name}.so") as installed:
                    checksum = digest(source)
                    if digest(installed) != checksum:
                        raise ValueError(f"{name} differs from its packaged copy")
                    print(f"{name} SHA-256: {checksum}")
        # The temporary directory and destination share a filesystem. Publishing
        # the verified file through a hard link also refuses a raced-in output.
        os.link(signed, args.output)
    with args.output.open("rb") as stream:
        print(f"APK SHA-256: {digest(stream)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for argument in ("player", "effects", "corpus", "output"):
        parser.add_argument(f"--{argument}", type=Path, required=True)
    sdk = os.environ.get("ANDROID_HOME")
    parser.add_argument("--sdk", type=Path, default=sdk, required=not sdk)
    parser.add_argument("--build-tools", default="35.0.0")
    try:
        package(parser.parse_args())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Android player package failed: {error}\n")


if __name__ == "__main__":
    main()
