//! Per-VM bindings for a Cargo-generated bundle. All mutable state stays in
//! real retained Luau closures. File reads are explicit host safe-point calls.
use crate::{
    aot_bundle::{AotBundle, AotModule, AotNative},
    Error, Function, Result, Rustia,
};
use rustia_compiler::source_bundle::{resolve_relative_module, ContentDigest};
use rustia_parser::{parse_source, Expr, Stmt};
use rustia_vm::{vm::AotCallback, ModuleResolver, Program, ResolvedModule, RetainedValue, Vm};
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

mod live;
pub use live::{LiveActivation, LiveAotEdit, LiveAotMount, LiveApply};

/// Immutable accepted source and its per-mount, per-module revision.
#[derive(Clone, Debug)]
pub struct AotEdit(Arc<Revision>);
#[derive(Debug)]
struct Revision {
    path: &'static str,
    number: u64,
    source: String,
}
impl AotEdit {
    /// Canonical module key relative to the bundle root.
    pub fn path(&self) -> &'static str {
        self.0.path
    }
    /// Monotonically increasing within this mount and module.
    pub fn revision(&self) -> u64 {
        self.0.number
    }
    /// Exact source bytes accepted and running in this VM.
    pub fn source(&self) -> &str {
        &self.0.source
    }
}

struct Binding {
    module: &'static AotModule,
    captures: Vec<usize>,
    stock: RetainedValue,
    current: RetainedValue,
    accepted: Option<AotEdit>,
    revision: u64,
    promoted: bool,
}

/// One instantiated bundle and its override policy. Functions and state are
/// VM-owned. Passing another VM or a handle invalidated by reset is an error.
pub struct AotMount {
    bundle: &'static AotBundle,
    entry: Function,
    root: RetainedValue,
    directory: Option<PathBuf>,
    cohort: u32,
    helpers: BTreeMap<&'static str, Binding>,
}

impl AotBundle {
    fn prefix(&self) -> String {
        let mut prefix = String::from("@rustia/bundle/");
        for byte in self.registry {
            write!(prefix, "{byte:02x}").unwrap();
        }
        prefix.push('/');
        prefix
    }
    fn named_program(&self, module: &AotModule) -> Result<Program> {
        let identity = format!("{}{}", self.prefix(), module.path);
        let program = module.program().map_err(Error::embed)?;
        #[cfg(feature = "aot-evidence")]
        let program = program.with_packaged_module(&identity);
        Ok(program.with_source_name(Some(identity)))
    }
    fn permits_packaged_target(&self, parent: &AotModule, key: &str) -> bool {
        parent.imports.iter().any(|import| import.target == key)
            || self.declared.binary_search(&key).is_ok()
    }

    fn resolve_packaged_import(
        &self,
        parent: &AotModule,
        request: &str,
    ) -> Option<&'static AotModule> {
        parent
            .imports
            .iter()
            .find(|import| import.request == request)
            .and_then(|import| self.module(import.target))
            .or_else(|| {
                let key = resolve_relative_module(parent.path, request).ok()?;
                self.permits_packaged_target(parent, &key)
                    .then(|| self.module(&key))
                    .flatten()
            })
    }

    pub(crate) fn resolver(&'static self, fallback: Option<ModuleResolver>) -> ModuleResolver {
        let prefix = self.prefix();
        let deterministic = fallback.as_ref().is_none_or(ModuleResolver::deterministic);
        ModuleResolver::new_with_profile(
            move |request, referrer, profile| {
                if let Some(parent) = referrer
                    .and_then(|s| s.strip_prefix(&prefix))
                    .and_then(|p| self.module(p))
                {
                    if let Some(module) = self.resolve_packaged_import(parent, request) {
                        let program = self
                            .named_program(module)
                            .map_err(|error| module_error(error.to_string()))?;
                        return Ok(ResolvedModule::new(
                            format!("{prefix}{}", module.path),
                            program,
                        ));
                    }
                }
                match &fallback {
                    Some(resolver) => resolver.resolve_fallback(request, referrer, profile),
                    None => Err(module_error(format!(
                        "unknown bundle import {request:?} from {referrer:?}"
                    ))),
                }
            },
            deterministic,
        )
    }

    /// Validate the shipped entry for stateless hardened decisions.
    ///
    /// Pass the result to [`Rustia::invoke_entry_into`]. The same bytecode
    /// restrictions as [`Rustia::compile_entry`] apply, including the exclusion
    /// of nested functions. This does not install a module in a VM.
    pub fn stateless_entry(&self) -> Result<crate::CompiledEntry> {
        let module = self.entry_module()?;
        let program = self.named_program(module)?;
        let source_name = program
            .source_name
            .as_deref()
            .unwrap_or(self.entry)
            .to_owned();
        crate::CompiledEntry::from_program(source_name, program)
    }

    /// Run the bundled entry chunk in a fresh module environment and return all
    /// its results as live values in this VM. An empty return produces an empty
    /// vector. Explicit and trailing nils each occupy one result slot.
    ///
    /// Configure the builder with `aot_bundle` to resolve imports. Each call
    /// gets its own module-cache cohort. Failed installation rolls back guest
    /// state. Host callbacks retain their ordinary external effects.
    pub fn run(&'static self, lua: &mut Rustia) -> Result<Vec<crate::Value>> {
        let vm = lua.vm_mut();
        self.check_installation(vm)?;
        transaction(vm, |vm| {
            let module = self.entry_module()?;
            let cohort = vm.create_module_cohort().map_err(Error::from_engine)?;
            let env = vm.create_module_environment().map_err(Error::from_engine)?;
            let values = vm
                .run_installation_values_with_environment(&self.named_program(module)?, env, cohort)
                .map_err(Error::from_engine)?;
            crate::Value::retain_many(vm, &values)
        })
    }

    fn entry_module(&self) -> Result<&'static AotModule> {
        self.module(self.entry)
            .ok_or_else(|| Error::embed("missing bundle entry"))
    }

    fn check_installation(&self, vm: &Vm) -> Result<()> {
        vm.ensure_idle_capture_edit().map_err(Error::from_engine)?;
        if vm.profile() == rustia_vm::Profile::Puc51Compat {
            return Err(Error::embed(
                "bundle bytecode uses Luau table-constructor ordering",
            ));
        }
        Ok(())
    }

    /// Instantiate the entry once and bind its directly imported callbacks.
    /// Configure the builder with `aot_bundle` before mounting a bundle with
    /// imports. An override directory applies only to this mount's editable imports.
    /// Each override must be a regular file within [`AotMount::MAX_OVERRIDE_BYTES`].
    ///
    /// The stock image uses Luau constructor ordering. A PUC 5.1 profile
    /// requires bytecode built for its own ordering. Typed host schemas can
    /// execute guest code only through their scoped invocation.
    ///
    /// ```compile_fail
    /// fn outside_invocation<C: rustia::HostSchema>(
    ///     vm: &mut rustia::Rustia<C>, bundle: &'static rustia::AotBundle,
    /// ) {
    ///     let _mount = bundle.mount(vm, None);
    /// }
    /// ```
    pub fn mount(&'static self, lua: &mut Rustia, directory: Option<&Path>) -> Result<AotMount> {
        let vm = lua.vm_mut();
        self.check_installation(vm)?;
        transaction(vm, |vm| {
            let module = self.entry_module()?;
            let cohort = vm.create_module_cohort().map_err(Error::from_engine)?;
            let env = vm.create_module_environment().map_err(Error::from_engine)?;
            let root = vm
                .run_installation_with_environment(&self.named_program(module)?, env, cohort)
                .map_err(Error::from_engine)?;
            let root = vm.retain_value(root).map_err(Error::from_engine)?;
            let info = vm
                .retained_function_info(&root)
                .map_err(Error::from_engine)?;
            let mut game = AotMount {
                bundle: self,
                entry: Function::new(root.clone(), vm.decision_epoch()),
                root,
                directory: directory.map(Path::to_owned),
                cohort,
                helpers: BTreeMap::new(),
            };
            attach_stock(vm, &game.root, module, self)?;
            for index in 0..info.capture_count {
                let Some(capture) = vm
                    .retained_function_capture(&game.root, index)
                    .map_err(Error::from_engine)?
                else {
                    continue;
                };
                let Some(name) = capture.name else { continue };
                let Some(helper) = module
                    .imports
                    .iter()
                    .find(|i| i.alias == Some(&name))
                    .and_then(|i| self.module(i.target))
                else {
                    continue;
                };
                let expected = format!("{}{}", self.prefix(), helper.path);
                if !vm
                    .aot_import_matches(cohort, &expected, &capture.value)
                    .map_err(Error::from_engine)?
                {
                    if helper.moddable {
                        return Err(Error::embed(format!(
                            "editable import {name:?} differs from its required function"
                        )));
                    }
                    continue;
                }
                let actual = vm
                    .retained_function_info(&capture.value)
                    .map_err(Error::from_engine)?;
                if actual.source.as_deref() != Some(&expected) || actual.capture_count != 0 {
                    if helper.moddable {
                        return Err(Error::embed(format!(
                            "editable import {name:?} must return a stateless function"
                        )));
                    }
                    continue;
                }
                if let Some(binding) = game.helpers.get_mut(helper.path) {
                    binding.captures.push(index);
                } else {
                    attach_stock(vm, &capture.value, helper, self)?;
                    game.helpers.insert(
                        helper.path,
                        Binding {
                            module: helper,
                            captures: vec![index],
                            stock: capture.value.clone(),
                            current: capture.value,
                            accepted: None,
                            revision: 0,
                            promoted: false,
                        },
                    );
                }
            }
            if game.directory.is_some() {
                for module in self.modules.iter().filter(|m| m.moddable) {
                    game.reload_in(vm, module.path).map_err(|e| {
                        e.with_context(format!("opening override {:?}", module.path))
                    })?;
                }
            }
            Ok(game)
        })
    }
}

impl AotMount {
    /// Maximum source bytes per override file, including whitespace. Applies
    /// at startup and on reload. Interpreted helpers can use the full 256 KiB.
    pub const MAX_OVERRIDE_BYTES: usize = 256 * 1024;

    /// The original Luau entry closure, callable through the ordinary host API.
    pub fn entry(&self) -> &Function {
        &self.entry
    }
    /// Frozen edit for the currently accepted source, including a startup override.
    pub fn accepted_edit(&self, path: &str) -> Option<&AotEdit> {
        self.helpers.get(path)?.accepted.as_ref()
    }
    /// Whether the exact edit is still active and awaiting native promotion.
    pub fn is_current(&self, edit: &AotEdit) -> bool {
        self.helpers.get(edit.path()).is_some_and(|b| {
            !b.promoted
                && b.accepted
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(&current.0, &edit.0))
        })
    }
    /// Reload a declared file at an idle boundary. A new override returns a
    /// build token. Unchanged bytes and restoration of stock code return None.
    /// Only regular files up to [`Self::MAX_OVERRIDE_BYTES`] are accepted.
    /// A rejected file leaves the current code and state live.
    pub fn reload(&mut self, lua: &mut Rustia, path: &str) -> Result<Option<AotEdit>> {
        let vm = lua.vm_mut();
        self.root.value(vm).map_err(Error::from_engine)?;
        vm.ensure_idle_capture_edit().map_err(Error::from_engine)?;
        self.reload_in(vm, path)
            .map_err(|e| e.with_context(format!("reloading {path:?}")))
    }
    fn reload_in(&mut self, vm: &mut Vm, path: &str) -> Result<Option<AotEdit>> {
        let dir = self
            .directory
            .as_ref()
            .ok_or_else(|| Error::embed("mount has no override directory"))?;
        let binding = self
            .helpers
            .get_mut(path)
            .filter(|b| b.module.moddable)
            .ok_or_else(|| Error::embed(format!("no editable direct import {path:?}")))?;
        let bytes = read_override(dir, binding.module.path)?;
        let stock = bytes.as_ref().is_none_or(|bytes| {
            ContentDigest::of_bytes(bytes).as_bytes() == &binding.module.source_digest
        });
        if (stock && binding.accepted.is_none())
            || (!stock
                && binding
                    .accepted
                    .as_ref()
                    .is_some_and(|edit| Some(edit.source().as_bytes()) == bytes.as_deref()))
        {
            return Ok(None);
        }
        let revision = binding
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::embed("AOT revision overflow"))?;
        let edit = if stock {
            None
        } else {
            let source = String::from_utf8(bytes.expect("non-stock file exists"))
                .map_err(Error::external)?;
            Some(AotEdit(Arc::new(Revision {
                path: binding.module.path,
                number: revision,
                source,
            })))
        };
        let current = transaction(vm, |vm| {
            let current = if let Some(edit) = &edit {
                let chunk = parse_source(edit.source()).map_err(Error::from_engine)?;
                if !matches!(chunk.statements.as_slice(),
                    [Stmt::Return{value:Some(Expr::Function{params,is_vararg:false,..}),extra_values,..}] if params.len()==1 && extra_values.is_empty())
                {
                    return Err(Error::embed(
                        "editable helper must return a one-argument function",
                    ));
                }
                let name = format!("{}{}", self.bundle.prefix(), binding.module.path);
                let options =
                    rustia_compiler::CompileOptions::default().with_source(name, edit.source());
                let program = rustia_compiler::compile_with_options(&chunk, options)
                    .map_err(Error::from_engine)?;
                let env = vm
                    .retained_function_environment(&binding.stock)
                    .map_err(Error::from_engine)?;
                let value = vm
                    .run_installation_with_environment(
                        &program,
                        env.value(vm).map_err(Error::from_engine)?,
                        self.cohort,
                    )
                    .map_err(Error::from_engine)?;
                vm.retain_value(value).map_err(Error::from_engine)?
            } else {
                binding.stock.clone()
            };
            let identity = format!("{}{}", self.bundle.prefix(), binding.module.path);
            vm.replace_aot_import(self.cohort, &identity, &binding.current, &current)
                .map_err(Error::from_engine)?;
            for &index in &binding.captures {
                vm.set_retained_function_capture(&self.root, index, &current)
                    .map_err(Error::from_engine)?;
            }
            Ok(current)
        })?;
        binding.current = current;
        binding.revision = revision;
        binding.accepted = edit.clone();
        binding.promoted = false;
        Ok(edit)
    }
    /// Associate trusted native code built from this exact edit. The callback
    /// must implement the same arithmetic as the emitted source. It may own a
    /// loaded library. Stale, duplicate, or cross-mount replies return false.
    pub fn activate(
        &mut self,
        lua: &mut Rustia,
        edit: &AotEdit,
        call: impl Fn(f64) -> f64 + Send + Sync + 'static,
    ) -> Result<bool> {
        let vm = lua.vm_mut();
        self.root.value(vm).map_err(Error::from_engine)?;
        vm.ensure_idle_capture_edit().map_err(Error::from_engine)?;
        if !self.is_current(edit) {
            return Ok(false);
        }
        let binding = self
            .helpers
            .get_mut(edit.path())
            .expect("current token has a binding");
        binding.promoted = vm
            .attach_aot_call(&binding.current, AotCallback::Scalar(Arc::new(call)))
            .map_err(Error::from_engine)?;
        Ok(binding.promoted)
    }

    /// Successful native calls for the active implementation of this module.
    pub fn native_calls(&self, lua: &Rustia, path: &str) -> Result<u64> {
        self.root.value(lua.vm()).map_err(Error::from_engine)?;
        let root = if path == self.bundle.entry {
            &self.root
        } else if let Some(binding) = self.helpers.get(path) {
            &binding.current
        } else if self.bundle.module(path).is_some() {
            return Ok(0);
        } else {
            return Err(Error::embed(format!("unknown bundle module {path:?}")));
        };
        lua.vm().aot_call_count(root).map_err(Error::from_engine)
    }
}

fn attach_stock(
    vm: &mut Vm,
    function: &RetainedValue,
    module: &AotModule,
    bundle: &AotBundle,
) -> Result<()> {
    let callback = match module.native {
        AotNative::Bytecode => return Ok(()),
        AotNative::Scalar(call) => AotCallback::Scalar(Arc::new(call)),
        AotNative::Numeric { capture, call } => AotCallback::Numeric { capture, call },
    };
    if vm
        .retained_numeric_call_matches(function, &bundle.named_program(module)?)
        .map_err(Error::from_engine)?
    {
        vm.attach_aot_call(function, callback)
            .map_err(Error::from_engine)?;
    }
    Ok(())
}

fn read_override(dir: &Path, path: &str) -> Result<Option<Vec<u8>>> {
    let file = dir.join(path);
    let resolved = match fs::canonicalize(&file) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::external(error)),
    };
    if !resolved.starts_with(dir.canonicalize().map_err(Error::external)?) {
        return Err(Error::embed(format!(
            "override {path:?} resolves outside its mount"
        )));
    }
    let limit = AotMount::MAX_OVERRIDE_BYTES;
    let too_large = || Error::embed(format!("override {path:?} exceeds {limit} bytes"));
    let check_file = |metadata: fs::Metadata| {
        if !metadata.is_file() {
            return Err(Error::embed(format!(
                "override {path:?} must be a regular file"
            )));
        }
        if metadata.len() > limit as u64 {
            return Err(too_large());
        }
        Ok(())
    };
    check_file(fs::metadata(&resolved).map_err(Error::external)?)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A save can replace the checked leaf before open. Check the handle
        // before reading, without following a new symlink or waiting on a FIFO.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let opened = options.open(resolved).map_err(Error::external)?;
    check_file(opened.metadata().map_err(Error::external)?)?;
    // The file may grow after its metadata was observed.
    let mut bytes = Vec::new();
    opened
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::external)?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    Ok(Some(bytes))
}

fn transaction<T>(vm: &mut Vm, body: impl FnOnce(&mut Vm) -> Result<T>) -> Result<T> {
    vm.begin_guest_transaction().map_err(Error::from_engine)?;
    match body(vm).and_then(|v| {
        vm.commit_guest_transaction()
            .map_err(Error::from_engine)
            .map(|()| v)
    }) {
        Ok(v) => Ok(v),
        Err(error) => {
            vm.rollback_guest_transaction();
            Err(error.installation_rolled_back())
        }
    }
}

fn module_error(message: String) -> rustia_vm::Error {
    rustia_vm::Error::new(rustia_vm::ErrorKind::RuntimeError { message })
}

#[cfg(test)]
#[path = "aot_tests.rs"]
mod tests;
