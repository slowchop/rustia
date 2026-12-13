use super::*;
use rustia_compiler::{aot_inventory::bodies, CompileOptions, ExperimentalO2Options};
use std::collections::BTreeSet;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
enum Admission {
    FrontendOnly,
    InitializerUnsupported,
    InitializerInput,
    ScalarInput,
    TraceInput,
    TraceOpcodeUnsupported { pc: usize, opcode: Opcode },
    ExportShapeUnsupported,
}

fn admission(
    index: Option<usize>,
    body: &Function,
    scalar: bool,
    trace: Option<&Function>,
    initializer: bool,
    frontend_only: bool,
) -> Admission {
    if frontend_only {
        return Admission::FrontendOnly;
    }
    let supported = if index.is_none() {
        if !initializer {
            return Admission::InitializerUnsupported;
        }
        Admission::InitializerInput
    } else if scalar && index == Some(0) {
        return Admission::ScalarInput;
    } else if trace.is_some_and(|trace| std::ptr::eq(trace, body)) {
        Admission::TraceInput
    } else {
        return Admission::ExportShapeUnsupported;
    };
    for (pc, instruction) in body.code.iter().copied().enumerate() {
        if crate::lowering::validate_operands(instruction).is_err() {
            return Admission::TraceOpcodeUnsupported {
                pc,
                opcode: instruction.op,
            };
        }
    }
    supported
}

#[test]
fn pinned_corpus_inventory() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = fs::read_to_string(repo.join("conformance/MANIFEST.tsv")).unwrap();
    for (mode, optimizer, frontend_only) in [
        ("default", ExperimentalO2Options::default(), false),
        (
            "reachability-exact",
            ExperimentalO2Options::reachability_exact(),
            true,
        ),
    ] {
        let mut inputs = [0; Opcode::ALL.len()];
        let mut counts = [0; 2];
        for row in manifest
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let fields: Vec<_> = row.splitn(7, '\t').collect();
            let [id, _, _, _, oracle, _, path] = fields.as_slice() else {
                panic!("malformed conformance row: {row}");
            };
            if *oracle != "luau-0.709" {
                continue;
            }
            let source = fs::read(repo.join(path)).unwrap();
            let options = CompileOptions {
                experimental_o2: optimizer,
                ..CompileOptions::default()
            }
            .with_source_bytes(*path, &source);
            let chunk = match rustia_parser::parse_source_bytes(&source) {
                Ok(chunk) => chunk,
                Err(error) => {
                    println!("fixture\t{mode}\t{id}\tparser-rejected\t{error:?}");
                    continue;
                }
            };
            let program = match rustia_compiler::compile_with_options(&chunk, options) {
                Ok(program) => program,
                Err(error) => {
                    println!("fixture\t{mode}\t{id}\tfrontend-rejected\t{error:?}");
                    continue;
                }
            };
            let trace = select_body(&chunk, &program, CompileTarget::Export).ok();
            let initializer = select_body(&chunk, &program, CompileTarget::Initializer).is_ok();
            let explicit_prototype = initializer;
            let scalar = crate::scalar::multiplier(&source).is_ok();
            for (index, body) in bodies(&program) {
                counts[usize::from(index.is_some())] += 1;
                let mut opcodes = BTreeSet::new();
                for step in &body.code {
                    inputs[step.op as usize] += 1;
                    opcodes.insert(step.op as u8);
                }
                let opcodes: Vec<_> = opcodes
                    .into_iter()
                    .map(|tag| Opcode::from_tag(tag).unwrap())
                    .collect();
                let verdict = admission(index, body, scalar, trace, initializer, frontend_only);
                let prototype = index.map(|_| {
                    admission(
                        index,
                        body,
                        false,
                        explicit_prototype.then_some(body),
                        false,
                        frontend_only,
                    )
                });
                println!("body\t{mode}\t{id}\t{index:?}\t{verdict:?}\t{opcodes:?}\tprototype={prototype:?}");
            }
        }
        assert!(counts.iter().all(|&count| count > 0), "{mode}: {counts:?}");
        for (opcode, count) in Opcode::ALL.into_iter().zip(inputs) {
            println!("opcode\t{mode}\t{opcode:?}\t{count}");
        }
    }
}

#[test]
fn inventory_covers_admitted_and_rejected_live_module_shapes() {
    // The pinned oracle corpus primarily executes whole scripts. These
    // controls exercise the exported-function form accepted by the live JIT.
    let classify = |source: &[u8]| {
        let chunk = rustia_parser::parse_source_bytes(source).unwrap();
        let program = rustia_compiler::compile(&chunk).unwrap();
        let scalar = crate::scalar::multiplier(source).is_ok();
        let trace = select_body(&chunk, &program, CompileTarget::Export).ok();
        let body = &program.functions[0];
        admission(Some(0), body, scalar, trace, false, false)
    };
    assert_eq!(
        classify(b"return function(base) return base * 2 end"),
        Admission::ScalarInput
    );
    assert_eq!(
        classify(b"return function(id) apply_damage(id, 20) end"),
        Admission::TraceInput
    );
    let chunk = rustia_parser::parse_source("return function() return 1 end").unwrap();
    let mut program = rustia_compiler::compile(&chunk).unwrap();
    program.functions[0].code[0] = Instruction::with_aux(Opcode::LoadConstWide, 0, 0, 0, -1);
    let body = &program.functions[0];
    assert_eq!(
        admission(
            Some(0),
            body,
            false,
            select_body(&chunk, &program, CompileTarget::Export).ok(),
            false,
            false
        ),
        Admission::TraceOpcodeUnsupported {
            pc: 0,
            opcode: Opcode::LoadConstWide
        }
    );
    assert_eq!(
        classify(b"local scale = 2; return function(base) return base * scale end"),
        Admission::TraceInput
    );
    assert_eq!(
        classify(b"local scale = 2; return function(base) scale += 1; return base * scale end"),
        Admission::ExportShapeUnsupported
    );
}

#[test]
fn whole_program_cranelift_execution_covers_initializer_and_nested_library_bodies() {
    use rustia_vm::{AotExecutionMode, Profile, Vm};

    const MODULE: &str = "library.luau";
    let source = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demos/gameplay-aot/counter/library.luau"),
    )
    .unwrap();
    let chunk = rustia_parser::parse_source_bytes(&source).unwrap();
    let program = rustia_compiler::compile_with_options(
        &chunk,
        CompileOptions::default().with_source_bytes(MODULE, &source),
    )
    .unwrap();
    let compiled = compile_program_bodies(program, 256 * 1024).unwrap();
    let run = |mode| {
        let mut vm = Vm::new(Profile::ReproducibleStandard);
        vm.start_aot_evidence(mode);
        let outputs = vm.run_evidence_values(&compiled).unwrap();
        let outputs: Vec<_> = outputs
            .into_iter()
            .map(|value| (value.as_number(), vm.string_value_bytes(value).unwrap()))
            .collect();
        (
            outputs,
            vm.executed_instructions(),
            vm.take_aot_evidence().unwrap(),
        )
    };
    let (interpreted, reference_clock, reference) = run(AotExecutionMode::InterpreterOnly);
    let (generated, native_clock, actual) = run(AotExecutionMode::Enabled);
    assert_eq!(interpreted, generated);
    assert_eq!(native_clock, reference_clock);
    assert_eq!(generated[2].1.as_deref(), Some(&b"b\0ab\0a"[..]));
    let bodies: Vec<_> = actual.bodies().keys().collect();
    assert_eq!(bodies.len(), 4);
    assert!(reference
        .bodies()
        .values()
        .all(|counts| counts.generated == 0));
    assert_eq!(
        bodies.iter().map(|body| body.prototype).collect::<Vec<_>>(),
        [None, Some(0), Some(1), Some(2)],
    );
    for body in bodies {
        actual
            .require_runtime_generated(MODULE, body.prototype)
            .unwrap();
    }
}

#[test]
#[ignore = "runs the strict pinned Luau corpus on a native host"]
fn strict_runtime_corpus() {
    strict_corpus_on_conformance_stack("native", compile_program_bodies);
}

#[test]
#[ignore = "runs the strict pinned Luau corpus through the portable executor"]
fn strict_portable_corpus() {
    strict_corpus_on_conformance_stack("portable", crate::portable::compile_program_bodies);
}

fn strict_corpus_on_conformance_stack(
    backend: &'static str,
    link: fn(Program, usize) -> Result<Program, CompileError>,
) {
    std::thread::Builder::new()
        .stack_size(rustia_conformance::CONFORMANCE_STACK_SIZE)
        .spawn(move || run_strict_corpus(backend, link))
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn run_strict_corpus(backend: &str, link: fn(Program, usize) -> Result<Program, CompileError>) {
    let repo = std::env::var_os("RUSTIA_JIT_CORPUS_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let mode = std::env::var("RUSTIA_JIT_CORPUS_MODE").unwrap_or_else(|_| "default".into());
    let selection = std::env::var("RUSTIA_JIT_CORPUS_CASE").ok();
    let report = rustia_conformance::compiled_corpus::run_runtime_corpus(
        &repo,
        &mode,
        selection.as_deref(),
        |program| link(program, 8 * 1024 * 1024).map_err(|error| error.to_string()),
    )
    .unwrap();
    for error in &report.failures {
        eprintln!("FAIL\t{backend}\t{mode}\t{error}");
    }
    println!(
        "{backend} {mode}: {} runtime passes, {} expected frontend rejections, {} failures",
        report.passed,
        report.frontend_rejections,
        report.failures.len()
    );
    assert!(report.failures.is_empty());
}

#[test]
fn runtime_opcode_control_covers_host_bytecode() {
    for (tier, link) in [
        ("native", compile_program_bodies as fn(Program, usize) -> _),
        ("portable", crate::portable::compile_program_bodies),
    ] {
        let [interpreted, generated] =
            rustia_conformance::compiled_corpus::run_runtime_opcode_control(|program| {
                link(program, 256 * 1024).map_err(|error| error.to_string())
            })
            .unwrap();
        println!("{tier}: interpreter={interpreted}; generated={generated}");
    }
}
