use super::*;
use rustia_compiler::{compile_with_options, CompileOptions, ExperimentalO2Options};
use rustia_vm::bundled_program;
use serde_json::Value;
use std::fs;

#[test]
fn inventories_nested_unused_bodies_and_only_mountable_generated_code() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let scripts = root.join("scripts");
    fs::create_dir(&scripts).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        r#"
[package.metadata.rustia.bundles.play]
root = "scripts"
entry = "combat.luau"
[package.metadata.rustia.bundles.nested]
root = "scripts"
entry = "nested.luau"
"#,
    )
    .unwrap();
    fs::write(scripts.join("combat.luau"), "local active = require('./active'); local unused = require('./unused'); return function(x) return active(x) end").unwrap();
    let arithmetic = "return function(x) return x * 2 end";
    for name in ["active.luau", "unused.luau"] {
        fs::write(scripts.join(name), arithmetic).unwrap();
    }
    fs::write(scripts.join("nested.luau"), "local function never(n) return function(x) if x < n then return x * n else return x / n end end end; return function(n) return n end").unwrap();
    crate::generate_all(root, root, |_| {}).unwrap();
    let bytes = fs::read(root.join("rustia-aot-inventory.json")).unwrap();
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        report["opcode_catalog"],
        serde_json::to_value(&Opcode::ALL[..]).unwrap()
    );
    let bundles = report["bundles"].as_array().unwrap();
    let mut saw_nested = false;
    let mut checked = 0;
    // The Rust declarations and inventory share the actual dependency order.
    // Decode every image to verify exact module identity, prototypes and PCs.
    for (i, bundle) in bundles.iter().enumerate() {
        for (j, module) in bundle["modules"].as_array().unwrap().iter().enumerate() {
            let path = module["path"].as_str().unwrap();
            let image = fs::read(root.join(format!("rustia-{i}-{j}.bin"))).unwrap();
            assert_eq!(
                module["bytecode_sha256"],
                ContentDigest::of_bytes(&image).to_string()
            );
            let program = bundled_program::decode(&image, path).unwrap();
            let entries = module["bodies"].as_array().unwrap();
            assert_eq!(entries.len(), program.functions.len() + 1);
            for ((prototype, f), row) in bodies(&program).zip(entries) {
                assert_eq!(row["prototype"], serde_json::to_value(prototype).unwrap());
                let ops = f.code.iter().map(|inst| inst.op).collect::<Vec<_>>();
                assert_eq!(row["opcodes"], serde_json::to_value(&ops).unwrap());
                let expected = if path == "active.luau" && prototype == Some(0) {
                    assert_eq!(module["mount_binding"], "direct-import-candidate");
                    assert_eq!(module["linked"], "scalar");
                    let native = program.aot_body_len(0, None).unwrap();
                    assert!(native > 0 && ops.contains(&Opcode::Mul));
                    native
                } else {
                    0
                };
                assert_eq!(row["generated_prefix_len"], expected);
                if path == "nested.luau" && ops.contains(&Opcode::Mul) {
                    assert!(ops.contains(&Opcode::Div));
                    saw_nested = true;
                }
            }
            if path == "unused.luau" {
                assert_eq!(module["linked"], "scalar");
                assert_eq!(module["mount_binding"], "none");
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 4);
    assert!(saw_nested);
    crate::generate_all(root, root, |_| {}).unwrap();
    assert_eq!(
        fs::read(root.join("rustia-aot-inventory.json")).unwrap(),
        bytes
    );
}

#[test]
fn inventory_uses_post_optimization_pcs() {
    let chunk = rustia_parser::parse_source(
        "return function(n) local total=0; for i=1,n do total += i end; return total end",
    )
    .unwrap();
    let with_compound_rewrite = |commit_late_compound_locals| {
        compile_with_options(
            &chunk,
            CompileOptions {
                experimental_o2: ExperimentalO2Options {
                    commit_late_compound_locals,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap()
    };
    let baseline = with_compound_rewrite(false);
    let optimized = with_compound_rewrite(true);
    let base = Module::new("x.luau", &baseline, &[], &Linked::Bytecode);
    let after = Module::new("x.luau", &optimized, &[], &Linked::Bytecode);
    assert_ne!(base.bodies[1].opcodes, after.bodies[1].opcodes);
    assert_eq!(
        after.bodies[1].opcodes,
        optimized.functions[0]
            .code
            .iter()
            .map(|step| step.op)
            .collect::<Vec<_>>()
    );
    assert!(after
        .bodies
        .iter()
        .all(|body| body.generated_prefix_len == 0));
}

#[test]
fn strict_checks_unused_prototypes_and_mixed_installs_only_complete_bodies() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let manifest =
        "[package.metadata.rustia.bundles.sample]\nroot='.'\nentry='entry.luau'\nmode='chunk'";
    fs::write(root.join("Cargo.toml"), manifest).unwrap();
    fs::write(
        root.join("entry.luau"),
        "local lib = require('./helper'); return 8",
    )
    .unwrap();
    fs::write(
        root.join("helper.luau"),
        "local function unused(x) local t = {}; t[x] = 9; return t end; return 1",
    )
    .unwrap();
    crate::generate_all(root, root, |_| {}).unwrap();

    let generated = fs::read_to_string(root.join("rustia_bundles.rs")).unwrap();
    assert!(generated.contains(".with_generated_bodies(&[Some(__rustia::GeneratedBody::of::<rustia_native_0_0::Body0>()), None])"));
    assert!(generated.contains("target: \"helper.luau\", alias: None"));
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("rustia-aot-inventory.json")).unwrap()).unwrap();
    let bundle = &report["bundles"][0];
    assert_eq!(bundle["mode"], "chunk");
    let helper = &bundle["modules"][0];
    assert_eq!(helper["path"], "helper.luau");
    assert_eq!(helper["linked"], "generated-bodies");
    for (slot, row) in helper["bodies"].as_array().unwrap().iter().enumerate() {
        let opcodes = row["opcodes"].as_array().unwrap();
        if slot == 0 {
            assert_eq!(row["prototype"], Value::Null);
            assert_eq!(row["generated_prefix_len"], opcodes.len());
            assert!(row.get("unsupported").is_none());
        } else {
            assert_eq!(row["prototype"], 0);
            assert_eq!(row["generated_prefix_len"], 0);
            let gaps = row["unsupported"].as_array().unwrap();
            assert!(gaps.len() >= 2);
            assert_eq!(gaps[0]["opcode"], "NewArray");
            for gap in gaps {
                assert_eq!(opcodes[gap["pc"].as_u64().unwrap() as usize], gap["opcode"]);
            }
        }
    }
    fs::write(
        root.join("Cargo.toml"),
        manifest.replace("'chunk'", "'strict-chunk'"),
    )
    .unwrap();
    let error = crate::generate_all(root, root, |_| {})
        .unwrap_err()
        .to_string();
    let first_pc = helper["bodies"][1]["unsupported"][0]["pc"]
        .as_u64()
        .unwrap();
    assert!(
        error.contains(&format!(
            "module \"helper.luau\", prototype 0, PC {first_pc} (NewArray)"
        )),
        "{error}"
    );
}

#[test]
fn strict_chunk_emits_rust_branches_calls_and_all_checkpoints() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("Cargo.toml"), "[package.metadata.rustia.bundles.sample]\nroot='.'\nentry='counter.luau'\nmode='strict-chunk'").unwrap();
    fs::write(root.join("counter.luau"), "local function add(x) if x > 0 then return x+2 end; return 0 end; total=0; for i=1,3 do local v=add(i); total+=v end; return total,add,nil").unwrap();
    crate::generate_all(root, root, |_| {}).unwrap();
    let generated = fs::read_to_string(root.join("rustia_bundles.rs")).unwrap();
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("rustia-aot-inventory.json")).unwrap()).unwrap();
    let rows = report["bundles"][0]["modules"][0]["bodies"]
        .as_array()
        .unwrap();
    assert_eq!(rows.len(), 2);
    let mut checks = 0;
    for row in rows {
        let n = row["opcodes"].as_array().unwrap().len();
        checks += n;
        assert_eq!(row["generated_prefix_len"], n);
    }
    assert_eq!(generated.matches("frame.checkpoint(").count(), checks);
    assert!(generated.contains("if frame.for_loop("));
    assert!(generated.contains("GeneratedExit::Call { next_pc:"));
    assert!(generated.contains("GeneratedExit::Pending { next_pc:"));
    assert!(generated.contains("GeneratedExit::Return {"));
}
