use crate::{
    inventory::{Bundle, Linked, Module},
    manifest::{Declaration, Mode},
};
use rustia_compiler::{
    callback_source::{select, Selection},
    compile_with_options,
    compiled_call::{generate_arithmetic_helper, generate_from_bundle},
    source_bundle::{
        package_dependency_edges, reload_initializer_shape, static_dependencies, ContentDigest,
        SourceBundle, StaticModule,
    },
    CompileOptions,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub(super) fn bundle(
    project: &Path,
    output: &Path,
    decl: &Declaration,
    index: usize,
    code: &mut String,
    track: &mut impl FnMut(&Path),
) -> Result<Bundle> {
    let project = project.canonicalize()?;
    let root = project.join(&decl.root);
    let resolved = root
        .canonicalize()
        .map_err(|e| format!("root {:?}: {e}", decl.root))?;
    if !resolved.starts_with(&project) || !resolved.is_dir() {
        return Err(format!(
            "bundle root {:?} must be a directory inside the Cargo package",
            decl.root
        )
        .into());
    }
    let roots: Vec<&str> = std::iter::once(decl.entry.as_str())
        .chain(decl.modules.iter().map(String::as_str))
        .collect();
    let frozen = read_reachable(&project, &root, &resolved, &roots, track)?;
    // The callback lowerer retains its eager graph admission and diagnostics.
    if decl.mode == Mode::Gameplay {
        frozen.static_module_graph(&roots)?;
    }
    let graph = frozen.package_module_graph(&roots)?;
    let source = |key: &str| std::str::from_utf8(frozen.source(key).expect("frozen graph module"));
    let mut inputs = Vec::new();
    let mut modules = Vec::new();
    let mut direct_targets = BTreeSet::new();
    for (i, module) in graph.modules.iter().enumerate() {
        let key = module.name.as_str();
        let bytes = frozen.source(key).expect("frozen graph module");
        let source = source(key)?;
        let chunk = rustia_parser::parse_source_bytes(bytes)?;
        let program = compile_with_options(
            &chunk,
            CompileOptions::default().with_source_bytes(key, bytes),
        )
        .map_err(|e| format!("{key}: {e}"))?;
        let image = rustia_vm::bundled_program::encode(&program)?;
        let image_name = format!("rustia-{index}-{i}.bin");
        fs::write(output.join(&image_name), &image)?;
        let native_module = format!("rustia_native_{index}_{i}");
        let (native, generated_bodies, active, inventory) = if decl.mode == Mode::Gameplay {
            let linked = if let Ok(rust) = generate_arithmetic_helper(source) {
                writeln!(code, "mod {native_module} {{\n{rust}\n}}")?;
                Linked::Scalar
            } else if key == decl.entry {
                if let Ok((generated, _)) = generate_from_bundle(&frozen, key) {
                    writeln!(
                        code,
                        "#[allow(unused_variables)] mod {native_module} {{\n{}\n}}",
                        generated.rust
                    )?;
                    Linked::Numeric(generated.capture_name)
                } else {
                    Linked::Bytecode
                }
            } else {
                Linked::Bytecode
            };

            let candidates = if key == decl.entry {
                if !matches!(chunk.statements.last(), Some(rustia_parser::Stmt::Return {
                value: Some(rustia_parser::Expr::Function {..}), extra_values, ..
            }) if extra_values.is_empty())
                {
                    return Err(
                        format!("entry {key:?} must export a returned callback function").into(),
                    );
                }
                match select(source, Selection::Returned) {
                    Ok(entry) => entry.direct_imports,
                    Err(_) if decl.moddable.is_empty() => Vec::new(),
                    Err(e) => return Err(format!("editable bundle entry {key:?}: {e}").into()),
                }
            } else {
                Vec::new()
            };
            let active = crate::editable::active_imports(
                decl,
                module,
                &chunk.statements,
                &program,
                &candidates,
            )?;
            (
                linked.descriptor(&native_module),
                String::new(),
                active,
                Module::new(key, &program, &image, &linked),
            )
        } else {
            let mut inventory = Module::new(key, &program, &image, &Linked::Bytecode);
            let descriptor = chunk_bodies(
                decl.mode,
                key,
                &native_module,
                &program,
                code,
                &mut inventory,
            )?;
            (
                Linked::Bytecode.descriptor(&native_module),
                descriptor,
                Vec::new(),
                inventory,
            )
        };
        modules.push(inventory);
        let imports = import_list(module, &active, &mut direct_targets);
        let digest = ContentDigest::of_bytes(bytes);
        let moddable = decl.moddable.contains(key);
        let reload_shape = if reload_initializer_shape(&chunk, &program) {
            static_dependencies(key, bytes)
                .ok()
                .map(|targets| format!(".with_reload_initializer_shape(&{targets:?})"))
                .unwrap_or_default()
        } else {
            String::new()
        };
        inputs.push(format!(
            "__rustia::AotModule::from_generated({key:?}, {:?}, {moddable}, &[{imports}], {native}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{image_name}\"))){generated_bodies}{reload_shape}",
            digest.as_bytes(),
        ));
    }
    for key in &decl.moddable {
        if decl.mode == Mode::Chunk {
            if key == &decl.entry || frozen.source(key).is_none() {
                return Err(format!(
                    "moddable chunk module {key:?} must be a packaged import other than the entry"
                )
                .into());
            }
            continue;
        }
        if !direct_targets.contains(key) {
            return Err(format!("moddable module {key:?} must be a direct helper import of the returned callback in {:?}", decl.entry).into());
        }
        let helper = rustia_parser::parse_source(source(key)?)?;
        if !matches!(helper.statements.as_slice(),
            [rustia_parser::Stmt::Return {value: Some(rustia_parser::Expr::Function { params, is_vararg: false, .. }), extra_values, ..}]
                if params.len() == 1 && extra_values.is_empty())
        {
            return Err(format!("stock moddable helper {key:?} must return a one-argument function without module-local state").into());
        }
    }
    let symbol = decl.name.to_ascii_uppercase();
    // Name the module array as a static so its bytecode cache has a fixed address.
    writeln!(
        code,
        "static __RUSTIA_MODULES_{index}: [__rustia::AotModule; {}] = [{}];",
        inputs.len(),
        inputs.join(",\n")
    )?;
    // Equal source bytes may be used by bundles with different computed-module
    // visibility or execution modes. Their resolver namespaces must stay distinct.
    let registry = ContentDigest::of_bytes(&serde_json::to_vec(&(
        "rustia-cargo-registry-v1",
        &decl.name,
        &decl.entry,
        decl.mode,
        &decl.modules,
        &decl.moddable,
        frozen.digest().as_bytes(),
        graph.digest.as_bytes(),
    ))?);
    writeln!(code, "pub static {symbol}: __rustia::AotBundle = __rustia::AotBundle::from_generated({:?}, {:?}, {:?}, &__RUSTIA_MODULES_{index}).with_registry({:?}, &{:?});",
        decl.entry, frozen.digest().as_bytes(), graph.digest.as_bytes(), registry.as_bytes(), decl.modules.iter().collect::<Vec<_>>())?;
    if decl.mode == Mode::Gameplay {
        for module in &mut modules {
            module.set_binding(
                module.path == decl.entry,
                direct_targets.contains(&module.path),
            );
        }
    }
    Ok(Bundle {
        mode: decl.mode,
        name: decl.name.clone(),
        declared_modules: decl.modules.iter().cloned().collect(),
        registry_sha256: registry.to_string(),
        entry: decl.entry.clone(),
        source_sha256: frozen.digest().to_string(),
        graph_sha256: graph.digest.to_string(),
        modules,
    })
}

fn chunk_bodies(
    mode: Mode,
    key: &str,
    module_name: &str,
    program: &rustia_vm::Program,
    code: &mut String,
    inventory: &mut Module,
) -> Result<String> {
    use rustia_compiler::{
        aot_inventory::bodies,
        generated_chunk::{generate_body, LoweredBody},
    };
    let mut generated = String::new();
    let mut slots = Vec::with_capacity(program.functions.len() + 1);
    for (slot, (prototype, _)) in bodies(program).enumerate() {
        let body = generate_body(program, prototype).map_err(|e| format!("{key}: {e}"))?;
        match body {
            LoweredBody::Generated(rust) => {
                generated.push_str(&rust);
                inventory.generated_body(slot, &[]);
                slots.push(format!(
                    "Some(__rustia::GeneratedBody::of::<{module_name}::Body{slot}>())"
                ));
            }
            LoweredBody::Unsupported(gaps) => {
                if mode == Mode::StrictChunk {
                    let body = prototype
                        .map_or_else(|| "initializer".into(), |i| format!("prototype {i}"));
                    let gap = &gaps[0];
                    return Err(format!(
                        "strict-chunk module {key:?}, {body}, PC {} ({:?}): {}",
                        gap.pc, gap.opcode, gap.reason
                    )
                    .into());
                }
                inventory.generated_body(slot, &gaps);
                slots.push("None".into());
            }
        }
    }
    if !generated.is_empty() {
        writeln!(
            code,
            "mod {module_name} {{ use super::__rustia;\n{generated}}}"
        )?;
    }
    Ok(format!(".with_generated_bodies(&[{}])", slots.join(", ")))
}

fn import_list(
    module: &StaticModule,
    direct: &[(String, Vec<u8>)],
    eligible: &mut BTreeSet<String>,
) -> String {
    module
        .requires
        .iter()
        .map(|edge| {
            let alias = edge.alias.as_ref().filter(|name| {
                direct
                    .iter()
                    .any(|(a, p)| a == *name && p == edge.request.as_bytes())
            });
            if alias.is_some() {
                eligible.insert(edge.target.clone());
            }
            format!(
                "__rustia::AotImport {{ request: {:?}, target: {:?}, alias: {alias:?} }}",
                edge.request, edge.target
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// Follow static imports instead of scanning unrelated files in the package tree.
// Read each reachable path exactly once. All subsequent passes use these bytes.
fn read_reachable(
    project: &Path,
    root: &Path,
    resolved_root: &Path,
    roots: &[&str],
    track: &mut impl FnMut(&Path),
) -> Result<SourceBundle> {
    let mut files = BTreeMap::new();
    let mut links = BTreeSet::new();
    let mut identities = BTreeMap::new();
    let mut pending: Vec<_> = roots
        .iter()
        .rev()
        .map(|key| ((*key).to_owned(), None::<String>))
        .collect();
    while let Some((key, imported_at)) = pending.pop() {
        if files.contains_key(&key) {
            continue;
        }
        let path = root.join(&key);
        if path.to_string_lossy().contains(['\r', '\n']) {
            return Err("Cargo build input paths cannot contain line breaks".into());
        }
        let source = imported_at.as_deref().unwrap_or("bundle declaration");
        let resolved = path
            .canonicalize()
            .map_err(|e| format!("{source}: module {key:?}: {e}"))?;
        if let Some(other) = identities.insert(resolved.clone(), key.clone()) {
            return Err(format!("{source}: ambiguous module identities {key:?} and {other:?} resolve to the same file").into());
        }
        if !resolved.starts_with(resolved_root) || !resolved.is_file() {
            return Err(
                format!("module {key:?} must resolve to a file inside the bundle root").into(),
            );
        }
        track_links(project, &path, &mut links, track)
            .map_err(|e| format!("module {key:?}: {e}"))?;
        track(&path);
        if resolved != path {
            track(&resolved);
        }
        let bytes = fs::read(resolved).map_err(|e| format!("module {key:?}: {e}"))?;
        pending.extend(
            package_dependency_edges(&key, &bytes)?
                .into_iter()
                .map(|edge| {
                    (
                        edge.target,
                        Some(format!("{key}:{}..{}", edge.span.start, edge.span.end)),
                    )
                }),
        );
        files.insert(key, bytes);
    }
    Ok(SourceBundle::new(files)?)
}

// Cargo follows an input file to read its mtime. Watch directory link entries too,
// including links in a link's target, so retargeting to older files rebuilds.
fn track_links(
    project: &Path,
    source: &Path,
    seen: &mut BTreeSet<PathBuf>,
    track: &mut impl FnMut(&Path),
) -> Result<()> {
    let mut pending = vec![source.to_owned()];
    while let Some(path) = pending.pop() {
        for prefix in path
            .ancestors()
            .take_while(|p| *p != project && p.starts_with(project))
        {
            if !fs::symlink_metadata(prefix)?.is_symlink() {
                continue;
            }
            let parent = prefix
                .parent()
                .ok_or("missing link parent")?
                .canonicalize()?;
            let name = prefix.file_name().ok_or("missing link name")?;
            let link = parent.join(name);
            if !seen.insert(link.clone()) {
                continue;
            }
            let target = parent.join(fs::read_link(&link)?);
            if !parent.starts_with(project)
                || !target.starts_with(project)
                || !link.canonicalize()?.starts_with(project)
            {
                return Err(format!(
                    "linked build input {link:?} must point inside the Cargo package"
                )
                .into());
            }
            if link.to_string_lossy().contains(['\r', '\n'])
                || target.to_string_lossy().contains(['\r', '\n'])
            {
                return Err("linked Cargo build input paths cannot contain line breaks".into());
            }
            track(&link);
            pending.push(target);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustia_vm::{Instruction, Opcode};

    #[test]
    fn unsupported_instruction_in_an_uncalled_prototype_is_reported_or_rejected() {
        let ast =
            rustia_parser::parse_source("local function unused() return 9 end; return 1").unwrap();
        let mut program = rustia_compiler::compile(&ast).unwrap();
        // Valid frontend bytecode now has a lowering for every opcode. Exercise
        // the same admission/reporting path using an unrepresentable operand.
        program.functions[0].code[0] = Instruction::with_aux(Opcode::LoadConstWide, 0, 0, 0, -1);
        let mut inventory = Module::new("helper.luau", &program, &[], &Linked::Bytecode);
        let slots = chunk_bodies(
            Mode::Chunk,
            "helper.luau",
            "body",
            &program,
            &mut String::new(),
            &mut inventory,
        )
        .unwrap();
        assert_eq!(
            slots,
            ".with_generated_bodies(&[Some(__rustia::GeneratedBody::of::<body::Body0>()), None])"
        );
        let report = serde_json::to_value(inventory).unwrap();
        let gap = &report["bodies"][1]["unsupported"][0];
        assert_eq!(gap["pc"], 0);
        assert_eq!(gap["opcode"], "LoadConstWide");
        assert_eq!(gap["reason"], "negative wide constant index");
        let mut inventory = Module::new("helper.luau", &program, &[], &Linked::Bytecode);
        let error = chunk_bodies(
            Mode::StrictChunk,
            "helper.luau",
            "body",
            &program,
            &mut String::new(),
            &mut inventory,
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "strict-chunk module \"helper.luau\", prototype 0, PC 0 (LoadConstWide): negative wide constant index");
    }
}
