use super::*;
use rustia_compiler::{compile_with_options, CompileOptions};
use rustia_vm::{bundled_program, Profile, Value, Vm, VmSettings};
use std::fs;

const SCORE: &str = "local damage=require('./damage')\nlocal score=0\nreturn function(x) score += damage(x) return score end";
const HELPER: &str = "-- Private source sentinel.\nreturn function(x) return x*2 end";
const MANIFEST: &str = "[package.metadata.rustia.bundles.gameplay]\nroot='scripts'\nentry='score.luau'\nmoddable=['damage.luau']";

#[test]
fn typed_manifest_rejects_mistakes() {
    for (config, message) in [
        (MANIFEST.replace("moddable", "modable"), "unknown"),
        (format!("{MANIFEST}\nmodules='choice.luau'"), "array"),
        (
            format!("{MANIFEST}\nmodules=['sub/../choice.luau']"),
            "canonical",
        ),
        (
            format!("{MANIFEST}\nmodules=['choice.luau','choice.luau']"),
            "duplicate",
        ),
        (
            format!("{MANIFEST}\nmodules=['damage.luau']"),
            "direct callback",
        ),
        (format!("{MANIFEST}\nmode=123"), "mode"),
        (format!("{MANIFEST}\nmode='stric-chunk'"), "mode"),
        (format!("{MANIFEST}\nmode='strict-chunk'"), "moddable paths"),
        (MANIFEST.replace("score.luau", "../score.luau"), "canonical"),
        (
            MANIFEST.replace("['damage.luau']", "'damage.luau'"),
            "array",
        ),
        (
            MANIFEST.replace("['damage.luau']", "['damage.luau','damage.luau']"),
            "duplicate",
        ),
        (MANIFEST.replace("gameplay", "2bad"), "identifier"),
        (
            format!(
                "{MANIFEST}\n[package.metadata.rustia.bundles.GAMEPLAY]\nroot='a'\nentry='b.luau'"
            ),
            "duplicate Rust identifier",
        ),
        (MANIFEST.replace("bundles.", "bundel."), "unknown"),
    ] {
        let error = manifest::read(&config)
            .err()
            .expect("malformed declaration");
        assert!(error.contains(message), "{error}");
    }
    let config = format!("{MANIFEST}\nmode='chunk'\nmodules=['damage.luau']");
    assert!(manifest::read(&config).is_ok());
}

#[test]
fn reachable_files_are_frozen_and_mistyped_imports_fail() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path();
    let scripts = project.join("scripts");
    let output = project.join("out");
    fs::create_dir(&scripts).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(project.join("Cargo.toml"), MANIFEST).unwrap();
    fs::write(scripts.join("score.luau"), SCORE).unwrap();
    fs::write(scripts.join("damage.luau"), HELPER).unwrap();
    fs::write(scripts.join("unused.luau"), "malformed unused file(").unwrap();

    let mut tracked = Vec::new();
    generate_all(project, &output, |p| {
        tracked.push(p.file_name().unwrap().to_owned())
    })
    .unwrap();
    assert_eq!(
        tracked,
        ["Cargo.toml", "score.luau", "damage.luau"].map(std::ffi::OsString::from)
    );
    let generated = fs::read_to_string(output.join("rustia_bundles.rs")).unwrap();
    assert!(generated.contains("pub static GAMEPLAY"));
    assert!(generated.contains("alias: Some(\"damage\")"));
    assert!(generated.contains("AotNative::Scalar"));
    let helper = generated
        .lines()
        .find(|line| line.contains("AotModule::from_generated(\"damage.luau\""))
        .unwrap();
    let importer = generated
        .lines()
        .find(|line| line.contains("AotModule::from_generated(\"score.luau\""))
        .unwrap();
    assert!(helper.contains(".with_reload_initializer_shape(&[])"));
    assert!(!importer.contains(".with_reload_initializer_shape("));
    assert!(!generated.contains("Private source sentinel"));
    fs::write(scripts.join("damage.luau"), HELPER.replace("x*2", "x*3")).unwrap();
    generate_all(project, &output, |_| {}).unwrap();
    assert_ne!(
        generated,
        fs::read_to_string(output.join("rustia_bundles.rs")).unwrap()
    );

    fs::write(
        scripts.join("score.luau"),
        SCORE.replace("'./damage'", "'./missing'"),
    )
    .unwrap();
    assert!(generate_all(project, &output, |_| {})
        .unwrap_err()
        .to_string()
        .contains("missing.luau"));
    fs::write(
        scripts.join("score.luau"),
        SCORE.replace("damage(x)", "damage"),
    )
    .unwrap();
    assert!(generate_all(project, &output, |_| {})
        .unwrap_err()
        .to_string()
        .contains("direct helper import"));
}

#[test]
fn program_image_retains_instructions_fuel_and_source_locations() {
    const PATH: &str = "game/score.luau";
    const SOURCE: &str = "-- hidden diagnostic text\nlocal score=0\nreturn function(x)\n score += x\n return score\nend";
    let chunk = rustia_parser::parse_source(SOURCE).unwrap();
    let authored =
        compile_with_options(&chunk, CompileOptions::default().with_source(PATH, SOURCE)).unwrap();
    let image = bundled_program::encode(&authored).unwrap();
    assert!(!image.windows(6).any(|w| w == b"hidden"));
    let restored = bundled_program::decode(&image, PATH).unwrap();
    assert_eq!(image, bundled_program::encode(&restored).unwrap());
    assert!(bundled_program::decode(&image[1..], PATH).is_err());
    let mut trailing = image.clone();
    trailing.push(0);
    assert!(bundled_program::decode(&trailing, PATH).is_err());
    fn outcome(
        program: &rustia_vm::Program,
    ) -> (
        u64,
        u64,
        Option<rustia_vm::error::ErrorLocation>,
        Option<(u32, u32)>,
    ) {
        let mut vm = Vm::with_settings(
            Profile::ReproducibleStandard,
            VmSettings {
                initial_fuel: Some(128),
                ..Default::default()
            },
        );
        let hit = vm.run(program).unwrap();
        let root = vm.retain_value(hit).unwrap();
        let next = vm
            .call_function(program, root.value(&vm).unwrap(), &[Value::number(7.)])
            .unwrap();
        let error = vm
            .call_function(program, root.value(&vm).unwrap(), &[Value::boolean(true)])
            .unwrap_err();
        (
            next.as_number().unwrap().to_bits(),
            vm.executed_instructions(),
            error.location,
            error.span,
        )
    }
    let expected = outcome(&authored);
    assert_eq!(expected.0, 7_f64.to_bits());
    assert!(expected.2.is_some());
    assert_eq!(outcome(&restored), expected);
    for fuel in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10] {
        let run = |program: &rustia_vm::Program| {
            let mut vm = Vm::with_settings(
                Profile::ReproducibleStandard,
                VmSettings {
                    initial_fuel: Some(fuel),
                    ..Default::default()
                },
            );
            vm.run(program)
                .and_then(|f| vm.call_function(program, f, &[Value::number(1.)]))
                .map(|v| v.as_number().unwrap().to_bits())
                .map_err(|e| e.to_string())
        };
        assert_eq!(run(&restored), run(&authored), "fuel {fuel}");
    }
}

#[test]
fn standalone_scalar_excludes_guest_lookups() {
    use rustia_compiler::compiled_call::generate_arithmetic_helper;
    assert!(
        generate_arithmetic_helper("return function(x) return (x+1)/3 end")
            .unwrap()
            .contains("pub fn run")
    );
    for source in [
        "return function(x) return math.abs(x) + 1 end",
        "return function(x) return external*x end",
        "return function(x) return x end",
    ] {
        assert!(generate_arithmetic_helper(source).is_err(), "{source}");
    }
}

#[test]
fn editable_bindings_cannot_be_retained_by_an_untracked_initializer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let scripts = root.join("scripts");
    std::fs::create_dir(&scripts).unwrap();
    std::fs::write(root.join("Cargo.toml"), MANIFEST).unwrap();
    std::fs::write(scripts.join("damage.luau"), HELPER).unwrap();
    for initializer in [
        "local alias=damage",
        "local aliases={damage}",
        "local alias=(require('./damage'))",
    ] {
        let entry = SCORE.replace("local score=0", &format!("{initializer}\nlocal score=0"));
        std::fs::write(scripts.join("score.luau"), entry).unwrap();
        let error = generate_all(root, root, |_| {}).unwrap_err().to_string();
        assert!(
            error.contains("initializer may retain an editable helper"),
            "{error}"
        );
    }
    let unused = SCORE.replace("damage(x)", "x");
    std::fs::write(scripts.join("score.luau"), unused).unwrap();
    assert!(generate_all(root, root, |_| {})
        .unwrap_err()
        .to_string()
        .contains("direct helper import"));
    let transitive = SCORE.replace(
        "local score=0",
        "local extra=require('./extra')\nlocal score=0",
    );
    std::fs::write(scripts.join("score.luau"), transitive).unwrap();
    std::fs::write(scripts.join("extra.luau"), SCORE).unwrap();
    assert!(generate_all(root, root, |_| {})
        .unwrap_err()
        .to_string()
        .contains("extra.luau imports editable module"));
    std::fs::write(
        root.join("Cargo.toml"),
        MANIFEST.replace("['damage.luau']", "[]"),
    )
    .unwrap();
    generate_all(root, root, |_| {}).unwrap();
}

#[cfg(unix)]
#[test]
fn watches_directory_links_hidden_in_link_targets() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().canonicalize().unwrap();
    let scripts = project.join("scripts");
    let versions = scripts.join("versions");
    fs::create_dir_all(versions.join("one")).unwrap();
    fs::create_dir(versions.join("two")).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        MANIFEST.replace("['damage.luau']", "['helpers/damage.luau']"),
    )
    .unwrap();
    fs::write(
        scripts.join("score.luau"),
        SCORE.replace("./damage", "./helpers/damage"),
    )
    .unwrap();
    fs::write(versions.join("one/damage.luau"), HELPER).unwrap();
    fs::write(
        versions.join("two/damage.luau"),
        HELPER.replace("x*2", "x*3"),
    )
    .unwrap();
    symlink("one", versions.join("current")).unwrap();
    symlink("versions/current", scripts.join("helpers")).unwrap();

    let mut paths = std::collections::BTreeSet::new();
    generate_all(&project, &project, |path| {
        paths.insert(path.to_owned());
    })
    .unwrap();
    for path in [
        "scripts/helpers",
        "scripts/versions/current",
        "scripts/versions/one/damage.luau",
    ] {
        assert!(
            paths.contains(&project.join(path)),
            "missing {path}: {paths:?}"
        );
    }
    let generated = fs::read(project.join("rustia_bundles.rs")).unwrap();
    symlink("two", versions.join("next")).unwrap();
    fs::rename(versions.join("next"), versions.join("current")).unwrap();
    generate_all(&project, &project, |_| {}).unwrap();
    assert_ne!(
        generated,
        fs::read(project.join("rustia_bundles.rs")).unwrap()
    );
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("damage.luau"), HELPER).unwrap();
    symlink(outside.path(), versions.join("next")).unwrap();
    fs::rename(versions.join("next"), versions.join("current")).unwrap();
    let error = generate_all(&project, &project, |_| {})
        .unwrap_err()
        .to_string();
    assert!(error.contains("inside the bundle root"), "{error}");
}

#[test]
fn candidates_are_watched_frozen_once_and_deterministically_ordered() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let manifest = "[package.metadata.rustia.bundles.game]\nroot='.'\nentry='main.luau'\nmode='chunk'\nmodules=['b.luau','a.luau']";
    fs::write(root.join("Cargo.toml"), manifest).unwrap();
    fs::write(
        root.join("main.luau"),
        "local r = require(choice); return r",
    )
    .unwrap();
    fs::write(
        root.join("a.luau"),
        "local d = require('./sub/inner'); return d",
    )
    .unwrap();
    fs::write(root.join("b.luau"), "return 2").unwrap();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/inner.luau"), "return 1").unwrap();
    fs::write(root.join("unlisted.luau"), "invalid outside the graph!").unwrap();
    let mut watched = Vec::new();
    generate_all(&root, &root, |p| watched.push(p.to_owned())).unwrap();
    watched.sort();
    assert_eq!(
        watched,
        [
            "Cargo.toml",
            "a.luau",
            "b.luau",
            "main.luau",
            "sub/inner.luau"
        ]
        .map(|p| root.join(p))
    );
    let output = || fs::read(root.join("rustia_bundles.rs")).unwrap();
    let first = output();
    fs::write(
        root.join("Cargo.toml"),
        manifest.replace("'b.luau','a.luau'", "'a.luau','b.luau'"),
    )
    .unwrap();
    generate_all(&root, &root, |_| {}).unwrap();
    assert_eq!(first, output());
    fs::write(root.join("b.luau"), "return 3").unwrap();
    generate_all(&root, &root, |_| {}).unwrap();
    assert_ne!(first, output());
    fs::remove_file(root.join("sub/inner.luau")).unwrap();
    let error = generate_all(&root, &root, |_| {}).unwrap_err().to_string();
    assert!(
        error.contains("a.luau:18..31") && error.contains("sub/inner.luau"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn declared_aliases_that_resolve_to_one_file_identify_both_keys() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("Cargo.toml"), "[package.metadata.rustia.bundles.game]\nroot='.'\nentry='main.luau'\nmodules=['m.luau','alias.luau']\nmode='chunk'").unwrap();
    fs::write(root.join("main.luau"), "return 0").unwrap();
    fs::write(root.join("m.luau"), "return 1").unwrap();
    std::os::unix::fs::symlink("m.luau", root.join("alias.luau")).unwrap();
    let error = generate_all(root, root, |_| {}).unwrap_err().to_string();
    assert!(
        error.contains("ambiguous") && error.contains("m.luau") && error.contains("alias.luau"),
        "{error}"
    );
}

#[test]
fn candidate_visibility_separates_registries_with_equal_frozen_sources() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let manifest =
        "[package.metadata.rustia.bundles.game]\nroot='.'\nentry='entry.luau'\nmode='chunk'";
    fs::write(
        root.join("entry.luau"),
        "local number = require('./value'); return number",
    )
    .unwrap();
    fs::write(root.join("value.luau"), "return 8").unwrap();
    let build = |manifest: &str| {
        fs::write(root.join("Cargo.toml"), manifest).unwrap();
        generate_all(root, root, |_| {}).unwrap();
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("rustia-aot-inventory.json")).unwrap())
                .unwrap();
        report["bundles"][0].clone()
    };
    let closed = build(manifest);
    let open = build(&format!("{manifest}\nmodules=['value.luau']"));
    assert_eq!(closed["source_sha256"], open["source_sha256"]);
    assert_ne!(closed["registry_sha256"], open["registry_sha256"]);
    assert_eq!(open["declared_modules"], serde_json::json!(["value.luau"]));
}
