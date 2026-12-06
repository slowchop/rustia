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

        await verifyContinuations(BrowserGame);
        await verifyLargeBody(BrowserGame);
        await verifyLazyBodies(BrowserGame);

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

async function verifyContinuations(BrowserGame) {
    const game = new BrowserGame();
    try {
        const loop = game.edit(`return function(base)
            local total = 0
            for i = 1, base do
                if i % 2 == 0 then total += i end
            end
            local ok, value = pcall(function(n) return n + 1 end, total)
            assert(ok)
            return value
        end`);
        try {
            equal(game.hit(8), 21);
            equal(game.compiled_entries(), 0);
            equal(game.promote(loop, await loop.compile()), true);
            equal(game.hit(8), 21);
            equal(game.score(), 42);
            equal(game.compiled_entries() > 1, true);
        } finally {
            loop.free();
        }

        const failing = game.edit(`return function(base)
            add_score(base)
            error("compiled attack failed")
        end`);
        try {
            equal(game.promote(failing, await failing.compile()), true);
            const before = game.compiled_entries();
            try {
                game.hit(7);
                throw new Error("attack unexpectedly succeeded");
            } catch (error) {
                if (!String(error).includes("compiled attack failed")) throw error;
            }
            equal(game.score(), 49);
            equal(game.compiled_entries() > before, true);
        } finally {
            failing.free();
        }

        const reentrant = game.edit(`return function(base)
            if base == 0 then return 3 end
            local again = debug.info(1, "f")
            local value = setmetatable({}, {__tostring = function()
                return tostring(again(0))
            end})
            return tonumber(\`{value}\`)
        end`);
        try {
            equal(game.hit(1), 3);
            equal(game.promote(reentrant, await reentrant.compile()), true);
            const before = game.compiled_entries();
            equal(game.hit(1), 3);
            equal(game.compiled_entries() > before + 1, true);
            equal(game.score(), 55);
        } finally {
            reentrant.free();
        }

        const unbounded = game.edit("return function() while true do end end");
        try {
            equal(game.promote(unbounded, await unbounded.compile()), true);
            const before = game.compiled_entries();
            try {
                game.hit(0);
                throw new Error("expected guest quota exhaustion");
            } catch (error) {
                if (!/fuel/i.test(String(error))) throw error;
            }
            equal(game.score(), 55);
            equal(game.compiled_entries() > before, true);
        } finally {
            unbounded.free();
        }
    } finally {
        game.free();
    }
}

async function verifyLargeBody(BrowserGame) {
    const game = new BrowserGame();
    try {
        const increments = "total += base\n".repeat(700);
        const edit = game.edit(`return function(base)
            local total = 0
            if base > 0 then
                for i = 1, 2 do
                    ${increments}
                end
            end
            local ok, value = pcall(function(n) return n + 1 end, total)
            assert(ok)
            return value
        end`);
        try {
            equal(game.hit(0), 1);
            equal(game.hit(2), 2801);
            equal(game.score(), 2802);
            equal(game.compiled_entries(), 0);
            equal(game.promote(edit, await edit.compile()), true);
            equal(game.hit(0), 1);
            equal(game.hit(2), 2801);
            equal(game.score(), 5604);
            equal(game.compiled_entries() > 2, true);
        } finally {
            edit.free();
        }
    } finally {
        game.free();
    }
}

async function verifyLazyBodies(BrowserGame) {
    const game = BrowserGame.lazy();
    const handles = [];
    const retain = edit => {
        handles.push(edit);
        return edit;
    };
    const source = bonus => `local bonus = ${bonus}
        return function(base)
            local function add(value)
                return value + bonus
            end
            return add(base)
        end`;
    try {
        const first = retain(game.edit(source(1)));
        const stale = retain(first.initializer());
        const staleResult = await stale.compile();

        const second = retain(game.edit(source(3)));
        const initializer = retain(second.initializer());
        const outer = retain(second.prototype(0));
        const inner = retain(second.prototype(1));
        const initializerResult = await initializer.compile();
        const prototypeResults = await Promise.all([outer.compile(), inner.compile()]);
        equal(game.promote(stale, staleResult), false);
        rejectPromotion(game, outer, initializerResult);
        equal(game.promote(outer, prototypeResults[0]), false);
        equal(game.promote(initializer, initializerResult), true);
        equal(initializer.compiled_entries(), 0);
        equal(game.hit(10), 13);
        equal(initializer.compiled_entries(), 1);
        equal(outer.compiled_entries(), 0);
        equal(inner.compiled_entries(), 0);

        equal(game.promote(initializer, initializerResult), false);
        equal(game.promote(outer, prototypeResults[0]), true);
        equal(game.promote(inner, prototypeResults[1]), true);
        equal(game.hit(20), 23);
        equal(game.score(), 36);
        equal(initializer.compiled_entries(), 1);
        equal(stale.compiled_entries(), 0);
        equal(outer.compiled_entries() > 0, true);
        equal(inner.compiled_entries() > 0, true);

        const third = retain(game.edit(source(5)));
        const late = retain(third.initializer());
        const totalBefore = game.compiled_entries();
        equal(game.hit(20), 25);
        equal(game.promote(late, await late.compile()), false);
        equal(game.hit(20), 25);
        equal(game.score(), 86);
        equal(late.compiled_entries(), 0);
        equal(game.compiled_entries(), totalBefore);
    } finally {
        for (const handle of handles) handle.free();
        game.free();
    }
}
