#!/usr/bin/env node
// Verify an external game's stock package survives both a source edit and removal of its inputs.
"use strict";

const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const demo = path.join(root, "demos/gameplay-aot");
const target = path.resolve(process.env.CARGO_TARGET_DIR || path.join(root, "target"));
const temp = fs.mkdtempSync(path.join(os.tmpdir(), "rustia-gameplay-"));
const game = path.join(temp, "source");
const empty = path.join(temp, "empty");
const binary = process.platform === "win32" ? "rustia-gameplay-example.exe" : "rustia-gameplay-example";

function packageGame(label) {
  execFileSync("cargo", ["build", "--release", "--locked", "--offline", "--target-dir", target], {
    cwd: game, stdio: "inherit",
  });
  const install = path.join(temp, label);
  fs.mkdirSync(install);
  const packaged = path.join(install, binary);
  fs.copyFileSync(path.join(target, "release", binary), packaged);
  assert.deepEqual(fs.readdirSync(install), [binary]);
  return packaged;
}

try {
  fs.mkdirSync(game);
  fs.mkdirSync(empty);
  for (const item of ["src", "scripts", "counter", "modules", "Cargo.lock", "build.rs"]) {
    fs.cpSync(path.join(demo, item), path.join(game, item), { recursive: true });
  }
  // Keep the normal downstream consumer manifest, pointing its path dependencies
  // back to the checkout being checked now that the game lives in a temporary directory.
  const manifest = fs.readFileSync(path.join(demo, "Cargo.toml"), "utf8")
    .replace(/"\.\.\/\.\.\/crates\/(rustia(?:-build)?)"/g, (_, name) => JSON.stringify(path.join(root, "crates", name)));
  fs.writeFileSync(path.join(game, "Cargo.toml"), manifest);
  const dependencies = execFileSync("cargo", [
    "tree", "--locked", "--offline", "--edges", "normal", "--prefix", "none",
  ], { cwd: game, encoding: "utf8" });
  assert.doesNotMatch(dependencies, /^(?:rustia-build|libloading) v/m);
  const stock = packageGame("stock");
  const examples = [
    ["rustia-chunk-example", "round score=22 award=6 results=3"],
    ["rustia-modules-example", "north=(12, 11) south=(14, 101)"],
  ];
  execFileSync("cargo", [
    "build", "--release", "--locked", "--offline", "--features", "aot-evidence",
    ...examples.flatMap(([name]) => ["--bin", name]), "--target-dir", target,
  ], { cwd: game, stdio: "inherit" });
  const packagedExamples = examples.map(([name, expected]) => {
    const executable = process.platform === "win32" ? name + ".exe" : name;
    const directory = path.join(temp, name);
    fs.mkdirSync(directory);
    const destination = path.join(directory, executable);
    fs.copyFileSync(path.join(target, "release", executable), destination);
    return { directory, executable, destination, expected };
  });
  const script = path.join(game, "scripts", "damage.luau");
  const before = fs.readFileSync(script, "utf8");
  const after = before.replace("base * 1", "base * 2");
  assert.notEqual(before, after);
  fs.writeFileSync(script, after);
  const edited = packageGame("edited");

  fs.rmSync(game, { recursive: true });
  for (const { directory, executable, destination, expected } of packagedExamples) {
    assert.deepEqual(fs.readdirSync(directory), [executable]);
    const actual = execFileSync(destination, { cwd: empty, env: { PATH: empty }, encoding: "utf8" }).trim();
    assert.equal(actual, expected);
    console.log(actual);
  }
  for (const [executable, expected] of [
    [stock, "stock score=10 enemy_hp=490 helper_calls=1"],
    [edited, "stock score=20 enemy_hp=480 helper_calls=1"],
  ]) {
    const actual = execFileSync(executable, { cwd: empty, env: { PATH: empty }, encoding: "utf8" }).trim();
    assert.equal(actual, expected);
    assert.equal(fs.readFileSync(executable).includes(Buffer.from("Ship this file separately only")), false);
    console.log(actual);
  }
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}
