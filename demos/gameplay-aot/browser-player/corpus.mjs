import init, { corpus_manifest } from "./player.js";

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

export async function runCorpus(mode, selection) {
    await init();
    const cases = corpus_manifest().split("\n")
        .filter(line => line && !line.startsWith("#"))
        .map(line => line.split("\t"))
        .filter(([id, , , , oracle]) => oracle === "luau-0.709" && (!selection || selection === id));
    if (!cases.length) throw new Error("no pinned fixture matched");

    const receipt = { mode, total: cases.length, passed: 0, frontendRejections: 0, failures: [] };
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
