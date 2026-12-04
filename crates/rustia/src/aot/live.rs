//! Transactional publication of host-supplied, frozen module edits.
use super::{module_error, transaction, AotBundle, AotMount, Error, Function, Result, Rustia};
use rustia_compiler::{
    compile_with_options,
    source_bundle::{
        reload_initializer_shape, resolve_relative_module, validate_module_key, ContentDigest,
    },
    CompileOptions,
};
use rustia_parser::parse_source_bytes;
use rustia_vm::{ModuleResolver, Program, ResolvedModule};
#[cfg(unix)]
use std::path::Path;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
};

#[cfg(unix)]
#[path = "mod_dir.rs"]
mod mod_dir;
#[cfg(unix)]
use mod_dir::ModDirectory;

type Sources = BTreeMap<&'static str, Arc<[u8]>>;

struct LiveRevision {
    sources: Sources,
    programs: BTreeMap<&'static str, Program>,
    program_bytes: usize,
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
    stock: Function,
    active: Function,
    active_revision: Option<Arc<LiveRevision>>,
    retained: Vec<Weak<LiveRevision>>,
    retention_limit: usize,
    pending: BTreeMap<&'static str, Option<Arc<[u8]>>>,
    pending_error: Option<String>,
    revision: u64,
    #[cfg(unix)]
    directories: Vec<ModDirectory>,
}

impl AotBundle {
    /// Install the packaged entry and enable explicit staging on this mount.
    /// Configure the VM with this bundle before mounting.
    pub fn mount_live(&'static self, lua: &mut Rustia) -> Result<LiveAotMount> {
        let stock = self.mount(lua, None)?;
        Ok(LiveAotMount {
            bundle: self,
            stock: stock.entry().clone(),
            active: stock.entry().clone(),
            active_revision: None,
            retained: Vec::new(),
            retention_limit: 8 * 1024 * 1024,
            pending: BTreeMap::new(),
            pending_error: None,
            revision: 0,
            #[cfg(unix)]
            directories: Vec::new(),
        })
    }
}

impl LiveAotMount {
    /// Current entry for a fresh action. A cloned function retains this revision.
    pub fn entry(&self) -> &Function {
        &self.active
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
            bytes = bytes.saturating_add(revision.program_bytes);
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
        if source.is_some_and(|bytes| {
            bytes.len()
                > self
                    .retention_limit
                    .saturating_sub(self.retained_override_bytes())
        }) {
            let message = format!("override {path:?} exceeds available live retention");
            self.pending_error = Some(message.clone());
            return Err(Error::embed(message));
        }
        self.pending.insert(module.path, source.map(Arc::from));
        Ok(())
    }

    /// Add an override directory with permissions for the named bundle paths.
    ///
    /// Directories are searched in the order added. Only declared editable
    /// paths may be granted. The mount keeps the opened directory handle.
    /// Hosts without confined directory lookup can supply bytes with [Self::stage].
    #[cfg(unix)]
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
    #[cfg(unix)]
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
                    if let Some(bytes) = directory.read(module.path, remaining)? {
                        if ContentDigest::of_bytes(&bytes).as_bytes() != &module.source_digest {
                            remaining -= bytes.len();
                            candidate = Some(Arc::from(bytes));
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

        let revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::embed("live revision overflow"))?;
        if sources.is_empty() {
            self.active = self.stock.clone();
            self.active_revision = None;
            self.revision = revision;
            self.discard();
            return Ok(LiveApply::Applied(revision));
        }

        let prefix = self.bundle.prefix();
        let mut programs: BTreeMap<&'static str, Program> = BTreeMap::new();
        let available = self
            .retention_limit
            .saturating_sub(self.retained_override_bytes());
        let mut program_bytes = 0usize;
        // Every initializer can be reached by a later computed import. Start
        // with a fresh cache and validate the full packaged module set.
        for module in self.bundle.modules {
            if let Some(source) = sources.get(module.path) {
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
            } else if !module.reload_initializer_shape() {
                return Ok(LiveApply::FreshInstanceRequired {
                    module: module.path,
                });
            }
        }

        let bundle = self.bundle;
        let entry = match programs.get(bundle.entry()) {
            Some(edited) => edited.clone(),
            None => bundle.named_program(bundle.entry_module()?)?,
        };
        let candidate = Arc::new(LiveRevision {
            sources,
            programs,
            program_bytes,
        });
        let view = Arc::clone(&candidate);
        let resolver = ModuleResolver::new(
            move |request, referrer| {
                let key = referrer
                    .and_then(|name| name.strip_prefix(&prefix))
                    .and_then(|parent| resolve_relative_module(parent, request).ok())
                    .ok_or_else(|| {
                        module_error(format!("invalid live bundle import {request:?}"))
                    })?;
                let program = match view.programs.get(key.as_str()) {
                    Some(edited) => edited.clone(),
                    None => {
                        let module = bundle.module(&key).ok_or_else(|| {
                            module_error(format!("unknown live bundle module {key:?}"))
                        })?;
                        bundle
                            .named_program(module)
                            .map_err(|error| module_error(error.to_string()))?
                    }
                };
                Ok(ResolvedModule::new(key, program))
            },
            true,
        );

        let active = transaction(vm, |vm| {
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
            Ok(Function::new(root, vm.decision_epoch()))
        })?;

        self.active = active;
        self.retained.push(Arc::downgrade(&candidate));
        self.active_revision = Some(candidate);
        self.revision = revision;
        self.discard();
        Ok(LiveApply::Applied(revision))
    }
}
