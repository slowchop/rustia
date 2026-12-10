//! Transactional publication of host-supplied, frozen module edits.
use super::{module_error, transaction, AotBundle, AotMount, Error, Function, Result, Rustia};
use rustia_compiler::{
    compile_with_options,
    source_bundle::{
        reload_initializer_shape, static_dependencies, validate_module_key, ContentDigest,
        MAX_STATIC_MODULE_DEPTH,
    },
    CompileOptions,
};
use rustia_parser::parse_source_bytes;
use rustia_vm::{vm::AotCallback, ModuleResolver, Program, ResolvedModule, RetainedValue, Vm};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
use std::path::Path;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, Weak,
    },
};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
#[path = "mod_dir.rs"]
mod mod_dir;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
use mod_dir::ModDirectory;

type Sources = BTreeMap<&'static str, Arc<[u8]>>;

struct LiveRevision {
    token: Arc<()>,
    sources: Sources,
    programs: Mutex<BTreeMap<&'static str, Program>>,
    program_bytes: AtomicUsize,
}

/// The exact published input for compiling one edited module.
#[derive(Clone, Debug)]
pub struct LiveAotEdit {
    token: Arc<()>,
    path: &'static str,
    source: Arc<[u8]>,
}

impl LiveAotEdit {
    /// Editable module path relative to the bundle root.
    pub fn path(&self) -> &'static str {
        self.path
    }

    /// The same frozen bytes that produced the active bytecode.
    pub fn source(&self) -> &[u8] {
        &self.source
    }

    /// Share the published source allocation with a background worker.
    pub fn shared_source(&self) -> Arc<[u8]> {
        Arc::clone(&self.source)
    }
}

/// Outcome of offering a trusted compiled callback to a live mount.
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum LiveActivation {
    /// The active helper will use the callback when VM policy admits it.
    Activated,
    /// The supplied edit does not belong to the active revision of this mount.
    Stale,
    /// Guest code has yet to complete the module's first require. Retry later.
    Unloaded,
    /// The original bytecode or an already installed callback takes precedence.
    Ineligible,
}

/// Result of applying staged edits at an idle point.
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum LiveApply {
    /// The mount published this revision.
    Applied(u64),
    /// The staged module contents already match the active revision.
    Unchanged,
    /// The candidate exceeds the space available while old revisions are held.
    /// Drop old actions or increase the limit, then retry Apply.
    RetentionDeferred,
    /// Rebuilding the named module requires starting a fresh instance.
    FreshInstanceRequired {
        /// Logical module path relative to the bundle root.
        module: &'static str,
    },
}

/// A bundle mounted for transactional source replacement in one VM.
///
/// Each published entry resolves imports against its own frozen module view.
/// Store shared gameplay state in the host. Retrieve the current entry for
/// each new action, and keep any active coroutine or retained closure alive
/// until that action finishes.
pub struct LiveAotMount {
    bundle: &'static AotBundle,
    active: Function,
    active_revision: Option<Arc<LiveRevision>>,
    active_cohort: Option<u32>,
    promoted: BTreeSet<&'static str>,
    retained: Vec<Weak<LiveRevision>>,
    retention_limit: usize,
    pending: BTreeMap<&'static str, Option<Arc<[u8]>>>,
    pending_error: Option<String>,
    revision: u64,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
    directories: Vec<ModDirectory>,
}

impl AotBundle {
    /// Install the packaged entry and enable explicit staging on this mount.
    /// Configure the VM with this bundle before mounting. Edited revisions
    /// import only modules allowed by the packaged bundle. Their module
    /// environment binds Rustia's original `require` for that closed view.
    /// Starting an instance directly from a fresh-instance-only edit remains
    /// the host's responsibility.
    pub fn mount_live(&'static self, lua: &mut Rustia) -> Result<LiveAotMount> {
        let stock = self.mount(lua, None)?;
        Ok(LiveAotMount {
            bundle: self,
            active: stock.entry().clone(),
            active_revision: None,
            active_cohort: None,
            promoted: BTreeSet::new(),
            retained: Vec::new(),
            retention_limit: 8 * 1024 * 1024,
            pending: BTreeMap::new(),
            pending_error: None,
            revision: 0,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
            directories: Vec::new(),
        })
    }
}

impl LiveAotMount {
    /// Current entry for a fresh action. A cloned function retains this revision.
    pub fn entry(&self) -> &Function {
        &self.active
    }

    /// Get the compiler input for a currently edited module.
    pub fn accepted_edit(&self, path: &str) -> Option<LiveAotEdit> {
        let revision = self.active_revision.as_ref()?;
        let (&path, source) = revision.sources.get_key_value(path)?;
        Some(LiveAotEdit {
            token: Arc::clone(&revision.token),
            path,
            source: Arc::clone(source),
        })
    }

    /// Offer trusted scalar code compiled from this exact edit.
    ///
    /// The callback must implement the arithmetic of the frozen source. Rustia
    /// validates the revision and VM admission, and keeps existing quota and
    /// interpreter fallback rules. The callback may retain an executable owner.
    pub fn activate_scalar(
        &mut self,
        lua: &mut Rustia,
        edit: &LiveAotEdit,
        call: impl Fn(f64) -> f64 + Send + Sync + 'static,
    ) -> Result<LiveActivation> {
        self.activate(lua, edit, |vm, root| {
            vm.attach_aot_call(root, AotCallback::LiveScalar(Arc::new(call)))
        })
    }

    /// Offer a trusted generated body that uses the VM's continuation ABI.
    /// It must implement the exact prototype in the frozen source. The frame
    /// provides the original registers, instruction accounting and VM calls.
    #[doc(hidden)]
    pub fn activate_generated(
        &mut self,
        lua: &mut Rustia,
        edit: &LiveAotEdit,
        body: impl Fn(
                &mut crate::GeneratedFrame<'_, '_, '_>,
                usize,
            ) -> crate::GeneratedResult<crate::GeneratedExit>
            + Send
            + Sync
            + 'static,
    ) -> Result<LiveActivation> {
        self.activate(lua, edit, |vm, root| {
            vm.attach_runtime_generated(root, crate::generated_frame::runtime_body(body))
        })
    }

    /// Attach trusted generated code for a specific prototype in the frozen edit.
    ///
    /// The module must have completed its first require. The compiler must emit
    /// code for the specified prototype index from the accepted source.
    pub fn activate_generated_prototype(
        &mut self,
        lua: &mut Rustia,
        edit: &LiveAotEdit,
        prototype: u32,
        body: impl Fn(
                &mut crate::GeneratedFrame<'_, '_, '_>,
                usize,
            ) -> crate::GeneratedResult<crate::GeneratedExit>
            + Send
            + Sync
            + 'static,
    ) -> Result<LiveActivation> {
        self.activate_inner(lua, edit, false, |vm, root| {
            vm.attach_runtime_generated_prototype(
                root,
                prototype,
                crate::generated_frame::runtime_body(body),
            )
        })
    }

    /// Offer trusted generated code for an edited module's next uncached require.
    ///
    /// The callback must implement the initializer of the exact edit. Rustia
    /// leaves an existing cached result or in-progress load alone. The bundle
    /// entry has already run during Apply and is ineligible. The mount refuses
    /// the upgrade if it would exceed the retention limit.
    pub fn activate_generated_initializer(
        &mut self,
        lua: &mut Rustia,
        edit: &LiveAotEdit,
        body: impl Fn(
                &mut crate::GeneratedFrame<'_, '_, '_>,
                usize,
            ) -> crate::GeneratedResult<crate::GeneratedExit>
            + Send
            + Sync
            + 'static,
    ) -> Result<LiveActivation> {
        let vm = lua.vm_mut();
        self.active.as_value().raw(vm, "live mount entry")?;
        vm.ensure_idle_capture_edit().map_err(Error::from_engine)?;
        let Some(view) = self
            .active_revision
            .as_ref()
            .filter(|view| Arc::ptr_eq(&view.token, &edit.token))
        else {
            return Ok(LiveActivation::Stale);
        };
        let cohort = self.active_cohort.expect("a published edit owns a cohort");
        let identity = format!("{}{}", self.bundle.prefix(), edit.path);
        if edit.path == self.bundle.entry()
            || vm
                .aot_import_has_started(cohort, &identity)
                .map_err(Error::from_engine)?
        {
            return Ok(LiveActivation::Ineligible);
        }

        let available = self
            .retention_limit
            .saturating_sub(self.retained_override_bytes());
        let mut programs = view
            .programs
            .lock()
            .map_err(|_| Error::embed("live module programs lock is poisoned"))?;
        let Some(extra_bytes) = programs.get_mut(edit.path).and_then(|program| {
            program
                .install_runtime_initializer(crate::generated_frame::runtime_body(body), available)
        }) else {
            return Ok(LiveActivation::Ineligible);
        };
        view.program_bytes.fetch_add(extra_bytes, Ordering::Relaxed);
        Ok(LiveActivation::Activated)
    }

    fn activate(
        &mut self,
        lua: &mut Rustia,
        edit: &LiveAotEdit,
        attach: impl FnOnce(&mut Vm, &RetainedValue) -> rustia_vm::Result<bool>,
    ) -> Result<LiveActivation> {
        self.activate_inner(lua, edit, true, attach)
    }

    fn activate_inner(
        &mut self,
        lua: &mut Rustia,
        edit: &LiveAotEdit,
        exported: bool,
        attach: impl FnOnce(&mut Vm, &RetainedValue) -> rustia_vm::Result<bool>,
    ) -> Result<LiveActivation> {
        let vm = lua.vm_mut();
        self.active.as_value().raw(vm, "live mount entry")?;
        vm.ensure_idle_capture_edit().map_err(Error::from_engine)?;
        if !self
            .active_revision
            .as_ref()
            .is_some_and(|view| Arc::ptr_eq(&view.token, &edit.token))
        {
            return Ok(LiveActivation::Stale);
        }
        if exported && self.promoted.contains(edit.path) {
            return Ok(LiveActivation::Ineligible);
        }
        let cohort = self.active_cohort.expect("a published edit owns a cohort");
        let identity = format!("{}{}", self.bundle.prefix(), edit.path);
        let Some(root) = vm
            .retain_aot_import(cohort, &identity)
            .map_err(Error::from_engine)?
        else {
            return Ok(LiveActivation::Unloaded);
        };
        if attach(vm, &root).map_err(Error::from_engine)? {
            if exported {
                self.promoted.insert(edit.path);
            }
            Ok(LiveActivation::Activated)
        } else {
            Ok(LiveActivation::Ineligible)
        }
    }

    /// Set the mount's logical retention limit in bytes. The default is 8 MiB.
    ///
    /// The limit covers retained override sources and edited resolver programs.
    /// The VM's own memory limit covers programs already loaded by guest calls.
    /// Lowering the limit defers further growth until enough old work exits.
    pub fn set_retention_limit(&mut self, bytes: usize) {
        self.retention_limit = bytes;
    }

    /// Logical bytes charged for staged and live override source and bytecode.
    pub fn retained_override_bytes(&self) -> usize {
        let mut seen = BTreeSet::new();
        let mut bytes = 0usize;
        let mut count_source = |source: &Arc<[u8]>| {
            if seen.insert(source.as_ptr()) {
                source.len()
            } else {
                0
            }
        };
        for revision in self.retained.iter().filter_map(Weak::upgrade) {
            bytes = bytes.saturating_add(revision.program_bytes.load(Ordering::Relaxed));
            for source in revision.sources.values() {
                bytes = bytes.saturating_add(count_source(source));
            }
        }
        for source in self.pending.values().flatten() {
            bytes = bytes.saturating_add(count_source(source));
        }
        bytes
    }

    /// Stage exact bytes supplied by the host for a declared editable module.
    ///
    /// Pass `None` to restore the shipped module. A later call for the same
    /// path replaces that path in the pending set. Apply checks the complete
    /// set before running any initializer.
    pub fn stage(&mut self, path: &str, source: Option<&[u8]>) -> Result<()> {
        let Some(module) = self
            .bundle
            .module(path)
            .filter(|module| module.moddable && validate_module_key(path).is_ok())
        else {
            let message = format!("module {path:?} is not declared editable");
            self.pending_error = Some(message.clone());
            return Err(Error::embed(message));
        };
        if source.is_some_and(|bytes| bytes.len() > AotMount::MAX_OVERRIDE_BYTES) {
            let message = format!("override {path:?} exceeds the per-module byte limit");
            self.pending_error = Some(message.clone());
            return Err(Error::embed(message));
        }
        let source = source
            .filter(|bytes| ContentDigest::of_bytes(bytes).as_bytes() != &module.source_digest);
        self.pending.remove(module.path);
        let frozen = match source {
            Some(bytes) => match self.retain_source(
                module.path,
                bytes,
                self.retention_limit
                    .saturating_sub(self.retained_override_bytes()),
            ) {
                Ok((frozen, _)) => Some(frozen),
                Err(error) => {
                    self.pending_error = Some(error.to_string());
                    return Err(error);
                }
            },
            None => None,
        };
        self.pending.insert(module.path, frozen);
        Ok(())
    }

    fn retain_source(
        &self,
        path: &str,
        bytes: &[u8],
        remaining: usize,
    ) -> Result<(Arc<[u8]>, usize)> {
        if let Some(active) = self
            .active_revision
            .as_ref()
            .and_then(|view| view.sources.get(path))
        {
            if active.as_ref() == bytes {
                return Ok((Arc::clone(active), 0));
            }
        }
        if bytes.len() > remaining {
            return Err(Error::embed(format!(
                "override {path:?} exceeds available live retention"
            )));
        }
        Ok((Arc::from(bytes), bytes.len()))
    }

    /// Add an override directory with permissions for the named bundle paths.
    ///
    /// Directories are searched in the order added. Only declared editable
    /// paths may be granted. The mount keeps the opened directory handle.
    /// Android permits one path component per grant. A host can supply bytes
    /// for nested modules with [Self::stage].
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
    pub fn add_mod_directory(&mut self, path: &Path, replacements: &[&str]) -> Result<()> {
        let grants = replacements
            .iter()
            .map(|&name| {
                self.bundle
                    .module(name)
                    .filter(|module| module.moddable && validate_module_key(name).is_ok())
                    .map(|module| module.path)
                    .ok_or_else(|| {
                        Error::embed(format!("module {name:?} is not declared editable"))
                    })
            })
            .collect::<Result<_>>()?;
        self.directories.push(ModDirectory::open(path, grants)?);
        Ok(())
    }

    /// Replace the pending set with a scan of this mount's override directories.
    ///
    /// A missing file reveals the next permissible copy. A winning file that
    /// cannot be read rejects the scan. Apply stays blocked until a successful
    /// scan or an explicit discard. Call this before the first gameplay entry
    /// to pick up overrides already present on disk.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
    pub fn stage_mod_files(&mut self) -> Result<()> {
        self.pending.clear();
        let outcome = (|| {
            let mut remaining = self
                .retention_limit
                .saturating_sub(self.retained_override_bytes());
            let mut pending = BTreeMap::new();
            for module in self.bundle.modules.iter().filter(|module| module.moddable) {
                let mut candidate = None;
                let mut granted = false;
                for directory in &self.directories {
                    if !directory.permits(module.path) {
                        continue;
                    }
                    granted = true;
                    if let Some(bytes) = directory.read(module.path)? {
                        if ContentDigest::of_bytes(&bytes).as_bytes() != &module.source_digest {
                            let (retained, charged) =
                                self.retain_source(module.path, &bytes, remaining)?;
                            remaining -= charged;
                            candidate = Some(retained);
                        }
                        break;
                    }
                }
                if granted {
                    pending.insert(module.path, candidate);
                }
            }
            Ok::<_, Error>(pending)
        })();
        match outcome {
            Ok(pending) => {
                self.pending = pending;
                self.pending_error = None;
                Ok(())
            }
            Err(error) => {
                self.pending_error = Some(error.to_string());
                Err(error)
            }
        }
    }

    /// Discard all staged changes and clear any rejected staging request.
    pub fn discard(&mut self) {
        self.pending.clear();
        self.pending_error = None;
    }

    /// Publish all staged changes together on the owning, idle VM.
    ///
    /// A compile or installation error preserves the active entry. A source
    /// error can be corrected by staging replacement bytes for the same path.
    /// After a rejected staging request, discard the pending set and restage.
    pub fn apply(&mut self, lua: &mut Rustia) -> Result<LiveApply> {
        let vm = lua.vm_mut();
        self.active.as_value().raw(vm, "live mount entry")?;
        self.bundle.check_installation(vm)?;
        if let Some(message) = &self.pending_error {
            return Err(Error::embed(message.clone()));
        }

        self.retained
            .retain(|revision| revision.strong_count() != 0);
        let active_sources = self
            .active_revision
            .as_ref()
            .map(|revision| &revision.sources);
        let mut sources = active_sources.cloned().unwrap_or_default();
        for (&path, bytes) in &self.pending {
            if let Some(bytes) = bytes {
                sources.insert(path, Arc::clone(bytes));
            } else {
                sources.remove(path);
            }
        }
        if active_sources.map_or(sources.is_empty(), |active| *active == sources) {
            self.discard();
            return Ok(LiveApply::Unchanged);
        }

        if !vm.reload_require_is_original() {
            return Err(Error::embed(
                "live reload requires the original global require",
            ));
        }

        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::embed("live revision overflow"))?;
        let prefix = self.bundle.prefix();
        let mut programs: BTreeMap<&'static str, Program> = BTreeMap::new();
        let mut initializer_graph = BTreeMap::new();
        let available = self
            .retention_limit
            .saturating_sub(self.retained_override_bytes());
        let mut program_bytes = 0usize;
        // Every initializer can be reached by a later computed import. Start
        // with a fresh cache and validate the full packaged module set.
        for module in self.bundle.modules {
            let imports = if let Some(source) = sources.get(module.path) {
                let chunk = parse_source_bytes(source).map_err(|error| {
                    Error::from_engine(error).with_context(format!("staging {:?}", module.path))
                })?;
                let options = CompileOptions::default()
                    .with_source_bytes(format!("{prefix}{}", module.path), source);
                let program = compile_with_options(&chunk, options).map_err(|error| {
                    Error::from_engine(error).with_context(format!("staging {:?}", module.path))
                })?;
                if !reload_initializer_shape(&chunk, &program) {
                    return Ok(LiveApply::FreshInstanceRequired {
                        module: module.path,
                    });
                }
                program_bytes =
                    program_bytes.saturating_add(program.reload_reserved_program_bytes());
                if program_bytes > available {
                    return Ok(LiveApply::RetentionDeferred);
                }
                programs.insert(module.path, program);
                static_dependencies(module.path, source).map_err(Error::external)?
            } else if let Some(imports) = module.reload_initializer_imports() {
                imports.iter().map(|&path| path.to_owned()).collect()
            } else {
                return Ok(LiveApply::FreshInstanceRequired {
                    module: module.path,
                });
            };
            let edges = imports
                .iter()
                .map(|target| {
                    self.bundle
                        .module(target)
                        .filter(|_| self.bundle.permits_packaged_target(module, target))
                        .map(|module| module.path)
                        .ok_or_else(|| {
                            Error::embed(format!(
                                "initializer {:?} cannot import {target:?}",
                                module.path
                            ))
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            initializer_graph.insert(module.path, edges);
        }
        validate_initializer_graph(&initializer_graph)?;

        let bundle = self.bundle;
        let entry = match programs.get(bundle.entry()) {
            Some(edited) => edited.clone(),
            None => bundle.named_program(bundle.entry_module()?)?,
        };
        let candidate = Arc::new(LiveRevision {
            token: Arc::new(()),
            sources,
            programs: Mutex::new(programs),
            program_bytes: AtomicUsize::new(program_bytes),
        });
        let view = Arc::clone(&candidate);
        let resolver = ModuleResolver::new(
            move |request, referrer| {
                let module = referrer
                    .and_then(|name| name.strip_prefix(&prefix))
                    .and_then(|path| bundle.module(path))
                    .and_then(|parent| bundle.resolve_packaged_import(parent, request))
                    .ok_or_else(|| {
                        module_error(format!(
                            "unknown bundle import {request:?} from {referrer:?}"
                        ))
                    })?;
                let edited = view
                    .programs
                    .lock()
                    .map_err(|_| module_error("live module programs lock is poisoned".into()))?
                    .get(module.path)
                    .cloned();
                let program = match edited {
                    Some(edited) => edited,
                    None => bundle
                        .named_program(module)
                        .map_err(|error| module_error(error.to_string()))?,
                };
                Ok(ResolvedModule::new(
                    format!("{prefix}{}", module.path),
                    program,
                ))
            },
            true,
        );

        let (active, cohort) = transaction(vm, |vm| {
            let cohort = vm
                .create_module_cohort_with_resolver(resolver)
                .map_err(Error::from_engine)?;
            let env = vm
                .create_reload_module_environment()
                .map_err(Error::from_engine)?;
            let value = vm
                .run_installation_with_environment(&entry, env, cohort)
                .map_err(Error::from_engine)?;
            let root = vm.retain_value(value).map_err(Error::from_engine)?;
            Ok((Function::new(root, vm.decision_epoch()), cohort))
        })?;

        self.active = active;
        self.retained.push(Arc::downgrade(&candidate));
        self.active_revision = Some(candidate);
        self.active_cohort = Some(cohort);
        self.promoted.clear();
        self.revision = revision;
        self.discard();
        Ok(LiveApply::Applied(revision))
    }
}

fn validate_initializer_graph(graph: &BTreeMap<&str, Vec<&str>>) -> Result<()> {
    fn visit<'a>(
        graph: &BTreeMap<&'a str, Vec<&'a str>>,
        path: &'a str,
        stack: &mut BTreeSet<&'a str>,
        heights: &mut BTreeMap<&'a str, usize>,
    ) -> Result<usize> {
        let limit = || {
            Error::embed(format!(
                "initializer graph exceeds {MAX_STATIC_MODULE_DEPTH} modules"
            ))
        };
        if let Some(&height) = heights.get(path) {
            return if stack.len() + height <= MAX_STATIC_MODULE_DEPTH {
                Ok(height)
            } else {
                Err(limit())
            };
        }
        if !stack.insert(path) {
            return Err(Error::embed(format!(
                "initializer dependency cycle at {path:?}"
            )));
        }
        if stack.len() > MAX_STATIC_MODULE_DEPTH {
            return Err(limit());
        }
        let mut height = 1;
        for &child in &graph[path] {
            height = height.max(1 + visit(graph, child, stack, heights)?);
        }
        stack.remove(path);
        heights.insert(path, height);
        Ok(height)
    }

    let mut stack = BTreeSet::new();
    let mut heights = BTreeMap::new();
    for &path in graph.keys() {
        visit(graph, path, &mut stack, &mut heights)?;
    }
    Ok(())
}
