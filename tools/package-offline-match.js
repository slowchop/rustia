#!/usr/bin/env node
// Produce both versions of a downstream game for execution on another target.
"use strict";

const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

function copyGameSource(root, game) {
  const demo = path.join(root, "demos/gameplay-aot");
  const inputs = ["src", "scripts", "counter", "modules", "match", "live-edit", "live-effects", "Cargo.lock", "build.rs"];
  for (const item of inputs) {
    fs.cpSync(path.join(demo, item), path.join(game, item), { recursive: true });
  }
  // Keep the normal downstream consumer manifest, pointing its path dependencies
  // back to the checkout being checked now that the game lives in a temporary directory.
  const manifest = fs.readFileSync(path.join(demo, "Cargo.toml"), "utf8")
    .replace(/"\.\.\/\.\.\/crates\/([\w-]+)"/g, (_, name) => JSON.stringify(path.join(root, "crates", name)));
  fs.writeFileSync(path.join(game, "Cargo.toml"), manifest);
}

function packageMatch(target, output) {
  const root = path.resolve(__dirname, "..");
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), "rustia-offline-match-"));
  const game = path.join(scratch, "source");
  try {
    // An existing directory may hold a previously verified release.
    fs.mkdirSync(output);
    fs.mkdirSync(game);
    copyGameSource(root, game);
    const build = path.resolve(process.env.CARGO_TARGET_DIR || path.join(scratch, "target"));
    const binary = "rustia-offline-match" +
      (target.startsWith("wasm") ? ".wasm" : target.includes("windows") ? ".exe" : "");
    for (const version of ["stock", "rebuilt"]) {
      if (version === "rebuilt") {
        const rules = path.join(game, "match", "ranked.luau");
        const before = fs.readFileSync(rules, "utf8");
        const after = before.replace("power * 2", "power * 3");
        assert.notEqual(after, before);
        fs.writeFileSync(rules, after);
      }
      execFileSync("cargo", ["build", "--locked", "--offline", "--release", "--features", "aot-evidence",
        "--bin", "rustia-offline-match", "--target", target, "--target-dir", build],
        { cwd: game, stdio: "inherit" });
      const destination = path.join(output, version);
      fs.mkdirSync(destination);
      fs.copyFileSync(path.join(build, target, "release", binary), path.join(destination, binary));
      assert.deepEqual(fs.readdirSync(destination), [binary]);
    }
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}

if (require.main === module) {
  const [target, output] = process.argv.slice(2);
  if (process.argv.length !== 4 || !target || !output) {
    throw new Error("usage: node tools/package-offline-match.js RUST_TARGET NEW_PACKAGE_DIR");
  }
  packageMatch(target, path.resolve(output));
}
module.exports = { copyGameSource };
