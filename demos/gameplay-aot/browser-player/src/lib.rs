//! Live compiled edits in a browser-hosted Rustia VM.
#![forbid(unsafe_code)]

use rustia::{
    GeneratedExit, GeneratedFrame, GeneratedResult, LiveActivation, LiveAotEdit, LiveAotMount,
    LiveApply, RuntimeStep, Rustia, RustiaBuilder,
};
use rustia_player_jit::{wasm, CompileTarget};
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};
use wasm_bindgen::{closure::ScopedClosure, prelude::*};

rustia::bundles!(scripts);

#[cfg(feature = "corpus")]
mod corpus;

#[wasm_bindgen(inline_js = "
const edits = new WeakMap();
const results = new WeakMap();
const callbacks = new Map();
let next = 0;

export function newCompileRequest(bytes, continuation) {
    const request = Object.freeze({});
    edits.set(request, { bytes: bytes.slice(), continuation });
    return request;
}

async function compileInWorker(bytes) {
    if (typeof Worker !== 'function') return WebAssembly.compile(bytes);
    const source = new Blob([`
        onmessage = async ({data}) => {
            try {
                postMessage({ module: await WebAssembly.compile(data) });
            } catch (error) {
                postMessage({ error: String(error) });
            }
        };
    `], { type: 'text/javascript' });
    const url = URL.createObjectURL(source);
    let worker;
    try {
        worker = new Worker(url);
        return await new Promise((resolve, reject) => {
            worker.onmessage = ({data}) => {
                if (data.error) reject(new WebAssembly.CompileError(data.error));
                else resolve(data.module);
            };
            worker.onerror = () => reject(new WebAssembly.CompileError('worker could not compile the edit'));
            worker.postMessage(bytes);
        });
    } finally {
        worker?.terminate();
        URL.revokeObjectURL(url);
    }
}

export async function compileRequest(request) {
    const input = edits.get(request);
    if (!input?.bytes.length) throw new WebAssembly.CompileError('unsupported edit');
    const module = await compileInWorker(input.bytes);
    const invoke = buildEntry(module, input.continuation);
    const result = Object.freeze({});
    results.set(result, { request, call: invoke });
    return result;
}

function buildEntry(module, continuation) {
    const exports = WebAssembly.Module.exports(module);
    const imports = WebAssembly.Module.imports(module);
    const expectedImport = continuation
        ? imports.length === 1 && imports[0].module === 'vm'
          && imports[0].name === 'step' && imports[0].kind === 'function'
        : imports.length === 0;
    if (!expectedImport || exports.length !== 1
        || exports[0].name !== 'call' || exports[0].kind !== 'function') {
        throw new WebAssembly.CompileError('invalid generated module');
    }
    let activeStep;
    const vm = { step(pc, low, high) {
        return activeStep(pc >>> 0, low >>> 0, high >>> 0);
    } };
    const call = new WebAssembly.Instance(module, { vm }).exports.call;
    if (call.length !== 1) throw new WebAssembly.CompileError('invalid generated export');
    return continuation ? (pc, step) => {
        // A VM step can synchronously call a metamethod that re-enters here.
        const previousStep = activeStep;
        activeStep = step;
        try { return call(pc); }
        finally { activeStep = previousStep; }
    } : call;
}

export function bindCorpusBody(bytes) {
    if (next >= 0xffffffff) throw new Error('compiled body handle limit');
    const call = buildEntry(new WebAssembly.Module(bytes), true);
    callbacks.set(++next, call);
    return next;
}

export function bindCompiled(request, result) {
    const compiled = results.get(result);
    if (!compiled || compiled.request !== request || next >= 0xffffffff) {
        throw new Error('compiled result does not belong to this edit');
    }
    callbacks.set(++next, compiled.call);
    return next;
}
export function callCompiled(id, argument) { return callbacks.get(id)(argument); }
export function callContinuation(id, pc, step) { return callbacks.get(id)(pc, step); }
export function dropCompiled(id) { callbacks.delete(id); }
")]
extern "C" {
    #[wasm_bindgen(js_name = newCompileRequest)]
    fn new_compile_request(bytes: Vec<u8>, continuation: bool) -> JsValue;
    #[wasm_bindgen(js_name = compileRequest)]
    fn compile_request(request: &JsValue) -> JsValue;
    #[wasm_bindgen(catch, js_name = bindCompiled)]
    fn bind_compiled(request: &JsValue, result: &JsValue) -> Result<u32, JsValue>;
    #[wasm_bindgen(js_name = callCompiled)]
    fn call_compiled(id: u32, argument: f64) -> f64;
    #[wasm_bindgen(catch, js_name = callContinuation)]
    fn call_continuation(
        id: u32,
        pc: u32,
        step: &ScopedClosure<'_, dyn FnMut(u32, u32, u32) -> u32>,
    ) -> Result<u32, JsValue>;
    #[cfg(feature = "corpus")]
    #[wasm_bindgen(catch, js_name = bindCorpusBody)]
    fn bind_corpus_body(bytes: Vec<u8>) -> Result<u32, JsValue>;
    #[wasm_bindgen(js_name = dropCompiled)]
    fn drop_compiled(id: u32);
}

struct CompiledBody(u32);

impl CompiledBody {
    fn call(&self, argument: f64) -> f64 {
        call_compiled(self.0, argument)
    }

    fn execute(
        &self,
        frame: &mut GeneratedFrame<'_, '_, '_>,
        pc: usize,
    ) -> GeneratedResult<GeneratedExit> {
        self.drive(pc, |pc, operands| {
            frame
                .execute_runtime_instruction(pc, operands)
                .map(|step| match step {
                    RuntimeStep::Next => Step::Next,
                    RuntimeStep::Branch => Step::Branch,
                    RuntimeStep::Exit(value) => Step::Exit(value),
                })
        })
        .unwrap_or_else(|| Err(frame.invalid_pc(pc)))
    }

    fn drive<T, E>(
        &self,
        pc: usize,
        mut execute: impl FnMut(usize, u64) -> Result<Step<T>, E>,
    ) -> Option<Result<T, E>> {
        let start = u32::try_from(pc).ok()?;
        let mut exit = None;
        let result = {
            let mut step = |pc: u32, low: u32, high: u32| {
                let operands = u64::from(low) | (u64::from(high) << 32);
                match execute(pc as usize, operands) {
                    Ok(Step::Next) => 0,
                    Ok(Step::Branch) => 1,
                    Ok(Step::Exit(value)) => {
                        exit = Some(Ok(value));
                        2
                    }
                    Err(error) => {
                        exit = Some(Err(error));
                        2
                    }
                }
            };
            let callback = ScopedClosure::borrow_mut_aborting(&mut step);
            call_continuation(self.0, start, &callback)
        };
        if matches!(result, Ok(0)) {
            exit
        } else {
            None
        }
    }
}

enum Step<T> {
    Next,
    Branch,
    Exit(T),
}

impl Drop for CompiledBody {
    fn drop(&mut self) {
        drop_compiled(self.0);
    }
}

#[wasm_bindgen]
pub struct Edit {
    accepted: LiveAotEdit,
    request: JsValue,
    target: CompileTarget,
    continuation: bool,
    entries: Arc<AtomicU32>,
}

impl Edit {
    fn prepare(accepted: LiveAotEdit, target: CompileTarget) -> Self {
        let scalar = match target {
            CompileTarget::Export => wasm::compile_scalar(accepted.source()),
            CompileTarget::Initializer | CompileTarget::Prototype(_) => None,
        };
        let continuation = scalar.is_none();
        let bytes = scalar.unwrap_or_else(|| {
            wasm::compile_continuation_target(accepted.source(), target).unwrap_or_default()
        });
        Self {
            accepted,
            request: new_compile_request(bytes, continuation),
            target,
            continuation,
            entries: Arc::new(AtomicU32::new(0)),
        }
    }
}

#[wasm_bindgen]
impl Edit {
    /// Return the JavaScript promise for this edit's opaque compiled result.
    pub fn compile(&self) -> JsValue {
        compile_request(&self.request)
    }

    pub fn initializer(&self) -> Self {
        Self::prepare(self.accepted.clone(), CompileTarget::Initializer)
    }

    pub fn prototype(&self, index: u32) -> Self {
        Self::prepare(self.accepted.clone(), CompileTarget::Prototype(index))
    }

    pub fn compiled_entries(&self) -> u32 {
        self.entries.load(Ordering::Relaxed)
    }
}

#[wasm_bindgen]
pub struct BrowserGame {
    vm: Rustia,
    mount: LiveAotMount,
    score: Arc<Mutex<f64>>,
    compiled_entries: Arc<AtomicU32>,
}

#[wasm_bindgen]
impl BrowserGame {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Result<Self, JsValue> {
        Self::with_bundle(&scripts::GAME)
    }

    /// A separate game whose editable helper is loaded on first use.
    pub fn lazy() -> Result<Self, JsValue> {
        Self::with_bundle(&scripts::LAZY)
    }

    fn with_bundle(bundle: &'static rustia::AotBundle) -> Result<Self, JsValue> {
        let score = Arc::new(Mutex::new(0.));
        let host_score = Arc::clone(&score);
        let mut vm = RustiaBuilder::standard()
            .fuel(10_000)
            .memory_limit_bytes(2 * 1024 * 1024)
            .aot_bundle(bundle)
            .build()
            .map_err(js_error)?;
        vm.add_effect_fn("add_score", move |damage: f64| {
            *host_score.lock().unwrap() += damage;
        })
        .map_err(js_error)?;
        let mount = bundle.mount_live(&mut vm).map_err(js_error)?;
        Ok(Self {
            vm,
            mount,
            score,
            compiled_entries: Arc::new(AtomicU32::new(0)),
        })
    }

    pub fn edit(&mut self, source: &str) -> Result<Edit, JsValue> {
        self.mount
            .stage("damage.luau", Some(source.as_bytes()))
            .map_err(js_error)?;
        match self.mount.apply(&mut self.vm).map_err(js_error)? {
            LiveApply::Applied(_) | LiveApply::Unchanged => {}
            reason => return Err(JsValue::from_str(&format!("{reason:?}"))),
        }
        self.mount
            .accepted_edit("damage.luau")
            .map(|accepted| Edit::prepare(accepted, CompileTarget::Export))
            .ok_or_else(|| JsValue::from_str("missing accepted edit"))
    }

    /// Install the opaque result of compiling this edit's generated bytes.
    pub fn promote(&mut self, edit: &Edit, result: &JsValue) -> Result<bool, JsValue> {
        let body = CompiledBody(bind_compiled(&edit.request, result)?);
        let total_entries = Arc::clone(&self.compiled_entries);
        let edit_entries = Arc::clone(&edit.entries);
        let entered = move || {
            edit_entries.fetch_add(1, Ordering::Relaxed);
            total_entries.fetch_add(1, Ordering::Relaxed);
        };
        let result = if edit.continuation {
            let execute = move |frame: &mut GeneratedFrame<'_, '_, '_>, pc| {
                entered();
                body.execute(frame, pc)
            };
            match edit.target {
                CompileTarget::Export => {
                    self.mount
                        .activate_generated(&mut self.vm, &edit.accepted, execute)
                }
                CompileTarget::Initializer => {
                    self.mount
                        .activate_generated_initializer(&mut self.vm, &edit.accepted, execute)
                }
                CompileTarget::Prototype(index) => self.mount.activate_generated_prototype(
                    &mut self.vm,
                    &edit.accepted,
                    index,
                    execute,
                ),
            }
        } else {
            self.mount
                .activate_scalar(&mut self.vm, &edit.accepted, move |argument| {
                    entered();
                    body.call(argument)
                })
        }
        .map_err(js_error)?;
        Ok(result == LiveActivation::Activated)
    }

    pub fn hit(&mut self, base: f64) -> Result<f64, JsValue> {
        self.mount
            .entry()
            .call(&mut self.vm, base)
            .map_err(js_error)
    }

    pub fn score(&self) -> f64 {
        *self.score.lock().unwrap()
    }

    pub fn compiled_entries(&self) -> u32 {
        self.compiled_entries.load(Ordering::Relaxed)
    }
}

fn js_error(error: rustia::Error) -> JsValue {
    JsValue::from_str(&error.report().to_string())
}
