import init, { run_corpus_case } from "./player.js";

const ready = init();
self.onmessage = async ({ data: { mode, id, path } }) => {
    try {
        await ready;
        const response = await fetch(new URL(path, import.meta.url));
        if (!response.ok) throw new Error(`fixture returned HTTP ${response.status}`);
        const bytes = new Uint8Array(await response.arrayBuffer());
        postMessage({ outcome: run_corpus_case(mode, id, path, bytes) });
    } catch (error) {
        postMessage({ failure: String(error) });
    }
};
