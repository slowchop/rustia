function equal(actual, expected) {
    if (actual !== expected) {
        throw new Error(`expected ${expected}, got ${actual}`);
    }
}

async function instantiate(edit, compile) {
    const module = await compile(edit.compile());
    equal(WebAssembly.Module.imports(module).length, 0);
    const exports = WebAssembly.Module.exports(module);
    equal(exports.length, 1);
    equal(exports[0].name, "call");
    equal(exports[0].kind, "function");
    return new WebAssembly.Instance(module).exports.call;
}

export async function verify(BrowserGame, compile) {
    const editable = new BrowserGame();
    const stock = new BrowserGame();
    try {
        equal(editable.hit(10), 10);
        const twice = editable.edit("return function(base) return base * 2 end");
        equal(editable.hit(10), 20);
        equal(editable.compiled_entries(), 0);
        const stale = instantiate(twice, compile);

        const triple = editable.edit("return function(base) return base * 3 end");
        equal(editable.hit(10), 30);
        equal(editable.score(), 60);
        equal(editable.promote(twice, await stale), false);
        const compiled = await instantiate(triple, compile);
        equal(editable.promote(triple, compiled), true);
        equal(editable.hit(10), 30);
        equal(editable.score(), 90);
        equal(editable.compiled_entries(), 1);
        equal(stock.hit(10), 10);
        equal(stock.score(), 10);
        equal(stock.compiled_entries(), 0);
        twice.free();
        triple.free();

        const fallback = editable.edit("return function(base) return base * 4 end");
        try {
            await instantiate(fallback, async () => {
                throw new WebAssembly.CompileError("runtime compilation unavailable");
            });
            throw new Error("compiler denial did not propagate");
        } catch (error) {
            if (!(error instanceof WebAssembly.CompileError)) {
                throw error;
            }
        }
        equal(editable.hit(10), 40);
        equal(editable.score(), 130);
        equal(editable.compiled_entries(), 1);
        fallback.free();
    } finally {
        editable.free();
        stock.free();
    }
}
