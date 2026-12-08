#!/usr/bin/env node
"use strict";
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { execFileSync, spawnSync } = require("node:child_process");
const root = path.resolve(__dirname, "..");
const runner = path.join(root, "tools/run-release-preflight.js");
const environment = { ...process.env };
delete environment.RUSTIA_PREFLIGHT_ROOT;
delete environment.GITHUB_ACTIONS;
const plan = JSON.parse(execFileSync(process.execPath, [runner, "--list"], {
  encoding: "utf8",
  env: environment,
}));
const trustedPlan = JSON.parse(execFileSync(process.execPath, [runner, "--list"], {
  encoding: "utf8",
  env: { ...environment, RUSTIA_PREFLIGHT_ROOT: root },
}));
assert.deepEqual(trustedPlan, plan);
const stages = new Set(["quick", "workspace", "release"]);
assert(plan.every(entry => stages.has(entry.stage)));
const matches = (command, args) => plan.filter(entry => entry.command === command && JSON.stringify(entry.args) === JSON.stringify(args));
assert.equal(matches("cargo", ["test", "--locked", "--workspace"]).length, 1);
assert.equal(matches("cargo", ["run", "--locked", "-p", "rustia-conformance", "--features", "aot-evidence", "--", "--check-aot-coverage", "."])[0].stage, "release");
assert.deepEqual(matches("python3", ["tools/test-compiled-corpus.py"]).map(entry => entry.stage), ["quick"]);
assert.deepEqual(matches("python3", ["tools/check-compiled-corpus.py", "--jobs", "2"]).map(entry => entry.stage), ["release"]);
assert.equal(matches("python3", ["tools/check-compiled-corpus.py", "--profile", "release", "--jobs", "2", "--case", "upstream.luau-0-709.calls", "--case", "upstream.luau-0-709.coroutine", "--case", "upstream.luau-0-709.pcall", "--case", "upstream.luau-0-709.errors"])[0].stage, "release");
assert.equal(matches("cargo", ["test", "--locked", "-p", "rustia-conformance", "--features", "compiled-corpus", "--lib", "compiled_corpus"])[0].stage, "release");
assert.equal(matches("cargo", ["run", "--release", "--locked", "-p", "rustia-conformance", "--", ".", "upstream.luau-0-709.calls"])[0].stage, "release");
assert.equal(matches("node", ["--test", "bench/memory-protocol.test.js"]).length, 1);
assert.equal(matches("node", ["tools/check-validated-push.js"]).length, 1);
assert.equal(matches("cargo", ["test", "--locked", "-p", "rustia-compiler", "--lib"])[0].stage, "quick");
for (const example of ["embedding", "chunk_builder", "mutable_objects", "live_values", "game_objects", "hardened_decision"]) {
  assert.equal(matches("cargo", ["run", "--locked", "-p", "rustia", "--example", example]).length, 1);
}
assert.equal(matches("cargo", ["fmt", "--manifest-path", "demos/web-live/Cargo.toml", "--", "--check"]).length, 1);
assert.equal(matches("cargo", ["clippy", "--locked", "--manifest-path", "demos/web-live/Cargo.toml", "--target", "wasm32-unknown-unknown", "--all-targets", "--", "-D", "warnings"]).length, 1);
for (const script of ["check-package-dry-runs", "verify-conformance-package", "check-external-facade", "check-facade-api", "check-gameplay-aot"]) {
  assert.equal(matches("node", [`tools/${script}.js`])[0].stage, "release");
}
for (const args of [["--stage", "typo"], ["--stage"], ["--skip-tests"]]) {
  assert.equal(spawnSync(process.execPath, [runner, ...args], {
    encoding: "utf8",
    env: environment,
  }).status, 2);
}
assert.notEqual(spawnSync(process.execPath, [runner, "--list"], {
  encoding: "utf8",
  env: { ...environment, RUSTIA_PREFLIGHT_ROOT: "relative" },
}).status, 0);
for (const args of [[]]) {
  assert.notEqual(spawnSync(process.execPath, [runner, ...args], {
    encoding: "utf8",
    env: { ...environment, RUSTIA_PREFLIGHT_ROOT: root },
  }).status, 0);
}
for (const stage of ["quick", "workspace", "release"]) {
  const staged = JSON.parse(execFileSync(process.execPath, [runner, "--list"], {
    encoding: "utf8",
    env: { ...environment, RUSTIA_PREFLIGHT_ROOT: root },
  })).filter(entry => entry.stage === stage ||
    (stage !== "quick" && entry.command === "cargo" && ["metadata", "fetch"].includes(entry.args[0])));
  assert(staged.length > 0, `protected ${stage} stage must retain commands`);
}
const githubPlan = JSON.parse(execFileSync(process.execPath, [runner, "--list"], {
  encoding: "utf8",
  env: { ...environment, GITHUB_ACTIONS: "true" },
}));
assert.deepEqual(githubPlan, plan.map(entry => {
  if (entry.command !== "python3" || entry.args[0] !== "tools/check-compiled-corpus.py") return entry;
  const args = [...entry.args];
  args[args.indexOf("--jobs") + 1] = "4";
  return { ...entry, args };
}));
const workflow = fs.readFileSync(path.join(root, ".github/workflows/ci.yml"), "utf8");
const hostedStages = ["quick", "workspace", "release-checks", "aot-coverage", "compiled-corpus"];
assert(workflow.includes(`stage: [${hostedStages.join(", ")}]`));
assert(plan.every(entry => hostedStages.includes(entry.hostedStage)));
assert(plan.every(entry => entry.stage === "release" || entry.stage === entry.hostedStage));
const coverageEntries = plan.filter(entry => entry.hostedStage === "aot-coverage");
assert.deepEqual(coverageEntries.map(entry => entry.args),
  [["run", "--locked", "-p", "rustia-conformance", "--features", "aot-evidence", "--", "--check-aot-coverage", "."]]);
assert.deepEqual(coverageEntries[0].extraEnv, { CARGO_PROFILE_DEV_OPT_LEVEL: "3" });
assert.deepEqual(plan.filter(entry => Object.hasOwn(entry.extraEnv, "CARGO_PROFILE_DEV_OPT_LEVEL")),
  coverageEntries);
assert.deepEqual(plan.filter(entry => entry.hostedStage === "compiled-corpus").map(entry => entry.args),
  [
    ["test", "--locked", "-p", "rustia-conformance", "--features", "compiled-corpus", "--lib", "compiled_corpus"],
    ["tools/check-compiled-corpus.py", "--jobs", "2"],
    ["tools/check-compiled-corpus.py", "--profile", "release", "--jobs", "2",
      "--case", "upstream.luau-0-709.calls", "--case", "upstream.luau-0-709.coroutine",
      "--case", "upstream.luau-0-709.pcall", "--case", "upstream.luau-0-709.errors"],
  ]);
assert(plan.some(entry => entry.hostedStage === "release-checks"));
assert(workflow.includes('run: test "$PREFLIGHT_RESULT" = success'));
assert(workflow.includes('needs: [release-preflight, webkit-runtime]'));
assert(workflow.includes('&& test "$WEBKIT_RESULT" = success'));
console.log("Preflight inventory, trusted-root selection, stage boundaries, and invalid-option rejection pass.");
