// Execute both published game binaries from a target-specific source-free package.
"use strict";

const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

async function browserOutput(page, bytes) {
  return page.evaluate(async (wasm) => {
    let memory;
    let exit;
    const output = [];
    const view = () => new DataView(memory.buffer);
    // This game only needs WASI's empty environment, standard output and exit.
    // WebAssembly instantiation rejects any other requested import.
    const imports = {
      environ_sizes_get(count, bytes) {
        view().setUint32(count, 0, true);
        view().setUint32(bytes, 0, true);
        return 0;
      },
      environ_get() { return 0; },
      fd_write(fd, vectors, count, written) {
        if (fd !== 1 && fd !== 2) return 8; // WASI EBADF
        let total = 0;
        for (let i = 0; i < count; i++) {
          const start = view().getUint32(vectors + 8 * i, true);
          const size = view().getUint32(vectors + 8 * i + 4, true);
          output.push(new Uint8Array(memory.buffer, start, size).slice());
          total += size;
        }
        view().setUint32(written, total, true);
        return 0;
      },
      proc_exit(code) { exit = code; throw exitSignal; },
    };
    const exitSignal = new Error("WASI process exited");
    const { instance } = await WebAssembly.instantiate(Uint8Array.from(atob(wasm), (character) => character.charCodeAt(0)), { wasi_snapshot_preview1: imports });
    memory = instance.exports.memory;
    try { instance.exports._start(); }
    catch (error) { if (error !== exitSignal || exit !== 0) throw error; }
    return await new Blob(output).text();
  }, bytes.toString("base64"));
}

async function run() {
  const [mode, folder] = process.argv.slice(2);
  if (!folder || !["native", "wasi", "chromium", "firefox", "webkit"].includes(mode))
    throw new Error("usage: node tools/run-offline-match.js native|wasi|chromium|firefox|webkit PACKAGE_DIR");
  const isolated = fs.mkdtempSync(path.join(os.tmpdir(), "offline-match-run-"));
  let browser;
  try {
    let page;
    if (mode !== "native" && mode !== "wasi") {
      const playwright = require(require.resolve("playwright", { paths: [path.join(__dirname, "browser")] }));
      browser = await playwright[mode].launch({ headless: true });
      const context = await browser.newContext({ offline: true });
      page = await context.newPage();
    }
    for (const [version, expected] of [
      ["stock", "ranked=6,14 hits=[6, 8] casual=3,7 hits=[3, 4]"],
      ["rebuilt", "ranked=9,21 hits=[9, 12] casual=3,7 hits=[3, 4]"],
    ]) {
      const dir = path.resolve(folder, version);
      const bin = "rustia-offline-match" + (mode !== "native" ? ".wasm" : process.platform === "win32" ? ".exe" : "");
      assert.deepEqual(fs.readdirSync(dir), [bin]);
      const file = path.join(dir, bin);
      const options = { cwd: isolated, env: { PATH: isolated }, encoding: "utf8" };
      let actual;
      if (page) actual = await browserOutput(page, fs.readFileSync(file));
      else if (mode === "native") actual = execFileSync(file, [], options);
      else actual = execFileSync(process.execPath, ["--disable-warning=ExperimentalWarning", "-e",
        'const m=new WebAssembly.Module(require("node:fs").readFileSync(process.argv[1]));' +
        'const w=new (require("node:wasi").WASI)({version:"preview1",args:[],env:{},preopens:{},returnOnExit:true});' +
        'process.exitCode=w.start(new WebAssembly.Instance(m,w.getImportObject()));', file], options);
      assert.equal(actual.trim(), expected);
      console.log(mode, version, actual.trim());
    }
  } finally {
    if (browser) await browser.close();
    fs.rmSync(isolated, { recursive: true, force: true });
  }
}
run().catch((error) => { console.error(error); process.exitCode = 1; });
