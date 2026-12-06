function equal(actual, expected) {
    if (actual !== expected) {
        throw new Error(`expected ${expected}, got ${actual}`);
    }
}

function rejectPromotion(game, edit, result) {
    try {
        game.promote(edit, result);
    } catch (error) {
        if (error.message === "compiled result does not belong to this edit") return;
        throw error;
    }
    throw new Error("a crossed or forged compilation result was accepted");
}

export async function verify(BrowserGame, denyWorkers) {
    const editable = new BrowserGame();
    const stock = new BrowserGame();
    try {
        equal(editable.hit(10), 10);
        const twice = editable.edit("return function(base) return base * 2 end");
        equal(editable.hit(10), 20);
        equal(editable.compiled_entries(), 0);
        const stale = twice.compile();

        const triple = editable.edit("return function(base) return base * 3 end");
        equal(editable.hit(10), 30);
        equal(editable.score(), 60);
        const old = await stale;
        equal(editable.promote(twice, old), false);
        rejectPromotion(editable, triple, old);
        rejectPromotion(editable, triple, input => input * 10);
        const compiled = await triple.compile();
        equal(editable.promote(triple, compiled), true);
        equal(editable.hit(10), 30);
        equal(editable.score(), 90);
        equal(editable.compiled_entries(), 1);
        equal(stock.hit(10), 10);
        equal(stock.score(), 10);
        equal(stock.compiled_entries(), 0);

        const twiceAgain = editable.edit("return function(base) return base * 2 end");
        rejectPromotion(editable, twiceAgain, old);
        twice.free();
        triple.free();
        twiceAgain.free();

        if (denyWorkers) {
            const fallback = editable.edit("return function(base) return base * 4 end");
            const blockedByPolicy = denyWorkers();
            try {
                await fallback.compile();
                throw new Error("browser policy allowed the worker");
            } catch (error) {
                if (error.name !== "SecurityError" && !(error instanceof WebAssembly.CompileError)) {
                    throw error;
                }
            }
            await blockedByPolicy;
            equal(editable.hit(10), 40);
            equal(editable.score(), 130);
            equal(editable.compiled_entries(), 1);
            fallback.free();
        }
    } finally {
        editable.free();
        stock.free();
    }
}
