package org.rustia.playerqualification;

import android.app.Activity;
import android.os.Bundle;
import android.util.Log;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

public final class RustiaAndroidTestActivity extends Activity {
    private int run(File directory, FileOutputStream receipt, String frontend,
                    String executable, String... args) throws Exception {
        File binary = new File(getApplicationInfo().nativeLibraryDir, executable);
        List<String> command = new ArrayList<>();
        command.add(binary.getAbsolutePath());
        Collections.addAll(command, args);
        ProcessBuilder builder = new ProcessBuilder(command);
        builder.directory(directory);
        builder.environment().clear();
        builder.environment().put("TMPDIR", getCacheDir().getAbsolutePath());
        builder.environment().put("RUSTIA_JIT_CORPUS_ROOT", getFilesDir().getAbsolutePath());
        builder.environment().put("RUSTIA_JIT_CORPUS_MODE", frontend);
        builder.redirectErrorStream(true);
        Process child = builder.start();
        try (InputStream output = child.getInputStream()) {
            byte[] buffer = new byte[4096];
            int count;
            while ((count = output.read(buffer)) != -1) {
                receipt.write(buffer, 0, count);
            }
            return child.waitFor();
        } finally {
            child.destroy();
        }
    }

    private int runMode(File directory, FileOutputStream receipt, int mode, int port) throws Exception {
        switch (mode) {
            case 0:
                if (port < 1 || port > 65535) {
                    throw new IllegalArgumentException("invalid network control port");
                }
                int result = run(directory, receipt, "", "libplayer.so", "mods", "127.0.0.1:" + port);
                return result == 0
                    ? run(directory, receipt, "", "libeffects.so", "--test-threads=1", "--nocapture")
                    : result;
            case 1:
            case 2:
                String frontend = mode == 1 ? "default" : "reachability-exact";
                return run(directory, receipt, frontend, "libcorpus.so",
                           "trace::coverage_tests::strict_runtime_corpus", "--exact", "--ignored", "--nocapture");
            case 3:
                return run(directory, receipt, "", "libcorpus.so",
                           "trace::coverage_tests::runtime_opcode_control_covers_host_bytecode", "--exact", "--nocapture");
            default:
                throw new IllegalArgumentException("unknown qualification mode");
        }
    }

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        int mode = getIntent().getIntExtra("mode", 0);
        int port = getIntent().getIntExtra("port", 0);
        new Thread(() -> {
            try {
                Path files = getFilesDir().toPath();
                File directory = Files.createTempDirectory(files, "run-").toFile();
                Path partial = Files.createTempFile(files, "receipt-", ".tmp");
                try (FileOutputStream receipt = new FileOutputStream(partial.toFile())) {
                    byte[] context = Files.readAllBytes(Paths.get("/proc/self/attr/current"));
                    String domain = new String(context, StandardCharsets.UTF_8).trim();
                    receipt.write((domain + "\n").getBytes(StandardCharsets.UTF_8));
                    int exit = runMode(directory, receipt, mode, port);
                    receipt.write(("exit=" + exit + "\n").getBytes(StandardCharsets.UTF_8));
                }
                Files.move(partial, files.resolve("receipt.txt"),
                           StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
            } catch (Exception error) {
                Log.e("RustiaQualification", "Execution failed", error);
            } finally {
                runOnUiThread(this::finish);
            }
        }, "rustia-qualification").start();
    }
}
