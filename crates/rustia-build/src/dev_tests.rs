use super::*;
use rustia::{AotBundle, AotImport, AotModule, AotNative, RustiaBuilder};
use std::{error::Error, time::Instant};

#[test]
fn saves_coalesce_per_module_and_preserve_queue_order() -> Result<(), Box<dyn Error>> {
    static IMPORTS: &[AotImport] = &[
        AotImport {
            request: "./a",
            target: "a.luau",
            alias: Some("a"),
        },
        AotImport {
            request: "./b",
            target: "b.luau",
            alias: Some("b"),
        },
    ];
    let module = |path, source: &str, moddable, imports| {
        let chunk = rustia_parser::parse_source(source).unwrap();
        let program = rustia_compiler::compile(&chunk).unwrap();
        let image = rustia_vm::bundled_program::encode(&program).unwrap().leak();
        AotModule::from_generated(path, [0; 32], moddable, imports, AotNative::Bytecode, image)
    };
    let entry =
        "local a=require('./a'); local b=require('./b'); return function(x) return a(x)+b(x) end";
    let stock = "return function(x) return x*1 end";
    let modules = vec![
        module("entry.luau", entry, false, IMPORTS),
        module("a.luau", stock, true, &[]),
        module("b.luau", stock, true, &[]),
    ]
    .leak();
    let bundle = Box::leak(Box::new(AotBundle::from_generated(
        "entry.luau",
        [0; 32],
        [0; 32],
        modules,
    )));
    let mods = tempfile::tempdir()?;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    let mut mount = bundle.mount(&mut vm, Some(mods.path()))?;
    let mut save = |path: &str, factor| -> Result<AotEdit, Box<dyn Error>> {
        fs::write(
            mods.path().join(path),
            format!("return function(x) return x*{factor} end"),
        )?;
        Ok(mount.reload(&mut vm, path)?.expect("accepted edit"))
    };
    let mut worker = DevCompiler::new(mods.path().join("build"));
    let a1 = save("a.luau", 2)?;
    let b1 = save("b.luau", 3)?;
    let a2 = save("a.luau", 4)?;
    let a3 = save("a.luau", 5)?;
    for edit in [&a1, &b1, &a2, &a3, &a2] {
        worker.submit(edit.clone())?;
    }
    // Each poll starts the next job. An older retry must not evict A3, and
    // repeated saves to A must leave B in its original position.
    for expected in [a1, b1, a3] {
        let deadline = Instant::now() + Duration::from_secs(120);
        let artifact = loop {
            if let Some(reply) = worker.try_ready() {
                break reply.into_result()?;
            }
            assert!(Instant::now() < deadline, "native worker did not finish");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(artifact.edit().path(), expected.path());
        assert_eq!(artifact.edit().revision(), expected.revision());
        assert!(artifact.path().is_file());
    }
    assert!(worker.running.is_none() && worker.pending.is_empty());
    Ok(())
}
