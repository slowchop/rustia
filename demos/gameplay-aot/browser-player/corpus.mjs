import init, { corpus_manifest, run_corpus_case, run_opcode_control } from "./player.js";

const workerUrl = new URL("corpus-worker.mjs", import.meta.url);
const caseTimeoutMs = 180_000;

function request(worker, input) {
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error("fixture exceeded the worker test window")), caseTimeoutMs);
        worker.onmessage = ({ data }) => {
            clearTimeout(timer);
            resolve(data);
        };
        worker.onerror = event => {
            clearTimeout(timer);
            reject(new Error(event.message || "fixture worker terminated"));
        };
        worker.postMessage(input);
    });
}

async function rejectChangedSource(mode, [id, , , , , , path]) {
    const response = await fetch(new URL(path, import.meta.url));
    if (!response.ok) throw new Error(`source control returned HTTP ${response.status}`);
    const original = new Uint8Array(await response.arrayBuffer());
    const bytes = new Uint8Array(original.length + 1);
    bytes.set(original);
    bytes[original.length] = 1;
    try {
        run_corpus_case(mode, id, path, bytes);
    } catch (error) {
        if (String(error) === "fixture source digest mismatch") return;
        throw error;
    }
    throw new Error("browser corpus accepted altered fixture bytes");
}

export async function runCorpus(mode, selection) {
    await init();
    const cases = corpus_manifest().split("\n")
        .filter(line => line && !line.startsWith("#"))
        .map(line => line.split("\t"))
        .filter(([id, , , , oracle]) => oracle === "luau-0.709" && (!selection || selection === id));
    if (!cases.length) throw new Error("no pinned fixture matched");

    await rejectChangedSource(mode, cases[0]);
    const receipt = { mode, total: cases.length, passed: 0, frontendRejections: 0, failures: [],
        changedSource: "rejected", opcodeControl: selection ? null : run_opcode_control() };
    let worker;
    try {
        for (const [id, , , , , , path] of cases) {
            try {
                worker ??= new Worker(workerUrl, { type: "module" });
                const { outcome, failure } = await request(worker, { mode, id, path });
                if (outcome === "pass") receipt.passed++;
                else if (outcome === "frontend-rejection") receipt.frontendRejections++;
                else throw new Error(failure ?? "worker returned an invalid outcome");
            } catch (error) {
                receipt.failures.push({ id, error: String(error) });
                worker?.terminate();
                worker = undefined;
            }
        }
    } finally {
        worker?.terminate();
    }
    return receipt;
}
