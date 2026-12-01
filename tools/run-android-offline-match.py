"""Install both source-free ARM64 games as Android apps on one selected emulator."""

import argparse
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import time
import uuid
import zipfile


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, timeout=120, **kwargs)


def package_and_run(package, serial, sdk, tools_version):
    platform = sdk / "platforms" / "android-35" / "android.jar"
    tools = sdk / "build-tools" / tools_version
    adb = sdk / "platform-tools" / "adb"
    identifier = "org.rustia.matchtest.t" + uuid.uuid4().hex
    expected = {
        "stock": "ranked=6,14 hits=[6, 8] casual=3,7 hits=[3, 4]",
        "rebuilt": "ranked=9,21 hits=[9, 12] casual=3,7 hits=[3, 4]",
    }
    with tempfile.TemporaryDirectory(prefix="rustia-match-apk-") as scratch:
        work = Path(scratch)
        manifest = work / "AndroidManifest.xml"
        manifest.write_text(f'''<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{identifier}">
  <uses-sdk android:minSdkVersion="28" android:targetSdkVersion="35" />
  <application android:label="Offline match" android:debuggable="true" android:extractNativeLibs="true" android:hasCode="true">
    <activity android:name=".MatchActivity" android:exported="true" />
  </application>
</manifest>''')
        java = work / "MatchActivity.java"
        java.write_text("package " + identifier + ";\n" + """
import android.app.Activity;
import android.os.Bundle;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;

public class MatchActivity extends Activity {
    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        try {
            File binary = new File(getApplicationInfo().nativeLibraryDir, "libmatch.so");
            ProcessBuilder builder = new ProcessBuilder(binary.getAbsolutePath());
            builder.directory(getFilesDir());
            builder.environment().clear();
            builder.redirectErrorStream(true);
            Process child = builder.start();
            File partial = new File(getFilesDir(), "running.txt");
            try (InputStream from = child.getInputStream(); FileOutputStream out = new FileOutputStream(partial)) {
                byte[] bytes = new byte[1024];
                int length;
                while ((length = from.read(bytes)) != -1) out.write(bytes, 0, length);
                out.write(("exit=" + child.waitFor() + "\\n").getBytes("UTF-8"));
            }
            if (!partial.renameTo(new File(getFilesDir(), "result.txt")))
                throw new IllegalStateException("cannot save result");
        } catch (Exception e) { throw new IllegalStateException(e); }
        finally { finish(); }
    }
}
""")
        classes = work / "classes"
        classes.mkdir()
        run("javac", "-source", "8", "-target", "8", "-bootclasspath", platform, "-d", classes, java)
        run(tools / "d8", "--min-api", "28", "--lib", platform, "--output", work, *classes.rglob("*.class"))
        base = work / "base.apk"
        run(tools / "aapt2", "link", "-I", platform, "--manifest", manifest, "-o", base)
        key = work / "test.jks"
        # An ephemeral key signs only the two test APKs in this directory.
        run("keytool", "-genkeypair", "-keystore", key, "-alias", "match", "-storepass", "test-only",
            "-keypass", "test-only", "-keyalg", "RSA", "-validity", "2", "-dname", "CN=Offline Match Test")
        for version, witness in expected.items():
            inputs = list((package / version).iterdir())
            if len(inputs) != 1 or inputs[0].name != "rustia-offline-match":
                raise ValueError(f"unexpected inputs in {version}")
            apk = work / f"{version}.apk"
            shutil.copy2(base, apk)
            with zipfile.ZipFile(apk, "a", zipfile.ZIP_DEFLATED) as archive:
                archive.write(work / "classes.dex", "classes.dex")
                archive.write(inputs[0], "lib/arm64-v8a/libmatch.so")
                if any(name.endswith(".luau") for name in archive.namelist()):
                    raise ValueError("game package contains a Luau source file")
            aligned = work / f"{version}-signed.apk"
            run(tools / "zipalign", "-f", "4", apk, aligned)
            run(tools / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:test-only", aligned)
            run(adb, "-s", serial, "install", aligned)
            try:
                run(adb, "-s", serial, "shell", "am", "start", "-W", "-n", f"{identifier}/.MatchActivity")
                for _ in range(30):
                    result = subprocess.run([adb, "-s", serial, "shell", "run-as", identifier,
                        "cat", "files/result.txt"], text=True, capture_output=True, timeout=10)
                    if result.returncode == 0:
                        if result.stdout.splitlines() != [witness, "exit=0"]:
                            raise RuntimeError(result.stdout)
                        print("Android", version, witness)
                        break
                    time.sleep(1)
                else:
                    raise RuntimeError(f"{version} did not return its score")
            finally:
                run(adb, "-s", serial, "uninstall", identifier)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial", help="serial of a booted Android ARM64 emulator")
    parser.add_argument("package", type=Path)
    parser.add_argument("--sdk", type=Path, default=os.environ.get("ANDROID_HOME"), required="ANDROID_HOME" not in os.environ)
    parser.add_argument("--build-tools", default="35.0.0")
    args = parser.parse_args()
    package_and_run(args.package, args.serial, args.sdk, args.build_tools)
