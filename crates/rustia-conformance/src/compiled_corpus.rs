//! Build and test statically linked shards with the same whole-body emitter as Cargo bundles.
use super::error_phases::ErrorPhases;
use super::*;
mod edge;
mod values;
use rustia_compiler::{
    aot_inventory::bodies,
    generated_chunk::{generate_body, LoweredBody},
    source_bundle::ContentDigest,
    ExperimentalO2Options,
};
use rustia_vm::{bundled_program, AotCodeOrigin, AotExecutionMode, GeneratedBody};
use std::fmt::Write;

const PRELUDE: &str = "@rustia/conformance-prelude";

/// VM adapter for the production emitter's generated Rust. The fixture driver uses the
/// low-level VM to install its privileged harness settings; the application facade is unchanged.
#[doc(hidden)]
pub mod abi {
    pub use rustia_vm::{vm::generated::GeneratedBuiltin, GeneratedExit};
    pub type GeneratedResult<T> = rustia_vm::Result<T>;
    pub type GeneratedFrame<'f, 'vm, 'host> = rustia_vm::GeneratedFrame<'vm, 'host>;
    pub trait AotGeneratedCode {
        fn execute(
            frame: &mut GeneratedFrame<'_, '_, '_>,
            pc: usize,
        ) -> GeneratedResult<GeneratedExit>;
    }
}

pub struct Frozen {
    pub image: &'static [u8],
    pub entries: &'static [Option<GeneratedBody>],
}
pub struct Artifact {
    pub index: usize,
    pub source_hash: &'static str,
    pub guest: Option<Frozen>,
    pub prelude: Option<Frozen>,
    pub rejection: Option<&'static str>,
}

fn optimize(mode: &str) -> Result<ExperimentalO2Options> {
    match mode {
        "default" => Ok(ExperimentalO2Options::default()),
        "reachability-exact" => Ok(ExperimentalO2Options::reachability_exact()),
        _ => Err(Error::new(
            "optimizer must be default or reachability-exact",
        )),
    }
}

fn freeze(program: &Program, out: &Path, key: &str, src: &mut String) -> Result<String> {
    let mut entries = vec![];
    writeln!(src, "mod {key} {{ use super::__rustia;").unwrap();
    for (slot, (prototype, _)) in bodies(program).enumerate() {
        match generate_body(program, prototype).map_err(|e| Error::new(e.to_string()))? {
            LoweredBody::Generated(body) => src.push_str(&body),
            LoweredBody::Unsupported(gaps) => {
                return Err(Error::new(format!(
                    "{key} prototype {prototype:?}: unsupported at PC {} {:?}: {}",
                    gaps[0].pc, gaps[0].opcode, gaps[0].reason
                )))
            }
        }
        entries.push(format!(
            "Some(<{key}::Body{slot} as __rustia::AotGeneratedCode>::execute)"
        ));
    }
    src.push_str("}\n");
    let file = format!("{key}.bin");
    let image = bundled_program::encode(program).map_err(Error::new)?;
    fs::write(out.join(&file), image).map_err(|e| Error::io(out, e))?;
    Ok(format!(
        "Frozen {{image:include_bytes!({file:?}),entries:&[{}]}}",
        entries.join(",")
    ))
}

/// Emit linked Rust entries and frozen bytecode for one manifest partition.
pub fn emit(repo: &Path, out: &Path, mode: &str, shard: usize, count: usize) -> Result<()> {
    let opts = optimize(mode)?;
    if count == 0 || shard >= count {
        return Err(Error::new("invalid shard index/count"));
    }
    fs::create_dir_all(out).map_err(|e| Error::io(out, e))?;
    let manifest = load_manifest_text(repo)?;
    let rows = parse_manifest_cases(&manifest)?;
    let phases = ErrorPhases::load(repo, &rows)?;
    let refs = load_ref_catalog(repo)?;
    let mut src=String::from("use rustia_conformance::compiled_corpus::{self as corpus,abi as __rustia,Artifact,Frozen};\n");
    let mut artifacts = Vec::new();
    let mut shared_preludes = BTreeMap::new();
    for (i, case) in rows.iter().enumerate().filter(|(i, _)| i % count == shard) {
        case.validate_metadata(&refs)?;
        match case.oracle {
            OracleStatus::PucLua515 | OracleStatus::RustiaOnly => continue,
            OracleStatus::Luau0709 => {}
            _ => {
                return Err(Error::new(format!(
                    "{}: unresolved oracle/implementation",
                    case.id
                )))
            }
        }
        let path = resolve_manifest_source_path(repo, case.path)?;
        let source = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(case.path);
        let hash = ContentDigest::of_bytes(&source).to_string();
        let frontend = compile_fixture(&source, name, case.profile, opts);
        phases.check_frontend(case, &frontend)?;
        let (guest, prelude, rejection) = match frontend {
            Err(e) => ("None".into(), "None".into(), format!("Some({e:?})")),
            Ok(program) => {
                let guest = freeze(&program, out, &format!("f{i}"), &mut src)
                    .map_err(|e| Error::new(format!("{} ({mode}): {e}", case.id)))?;
                let prelude = if let Some(p) = conformance_prelude(case.path).map_err(Error::new)? {
                    let bytes = bundled_program::encode(&p).map_err(Error::new)?;
                    let desc = match shared_preludes.get(&bytes) {
                        Some(desc) => desc,
                        None => {
                            let desc = freeze(&p, out, &format!("h{i}"), &mut src)?;
                            shared_preludes.entry(bytes).or_insert(desc)
                        }
                    };
                    format!("Some({desc})")
                } else {
                    "None".into()
                };
                (format!("Some({guest})"), prelude, "None".into())
            }
        };
        artifacts.push(format!("Artifact{{index:{i},source_hash:{hash:?},guest:{guest},prelude:{prelude},rejection:{rejection}}}"));
    }
    let edge = if shard == 0 {
        format!(
            "Some({})",
            freeze(&edge::program(), out, "host_control", &mut src)?
        )
    } else {
        "None".into()
    };
    writeln!(src,"fn main(){{ std::thread::Builder::new().stack_size(rustia_conformance::CONFORMANCE_STACK_SIZE).spawn(|| corpus::main(&[{}],{edge},{:?},{mode:?},{shard},{count})).unwrap().join().unwrap(); }}",artifacts.join(",\n"),ContentDigest::of_bytes(manifest.as_bytes()).to_string()).unwrap();
    fs::write(out.join("shard.rs"), src).map_err(|e| Error::io(out, e))
}

impl Frozen {
    fn install(&self, module: &str, source_name: &str) -> Result<Program> {
        let program = bundled_program::decode(self.image, module)
            .map_err(Error::new)?
            .with_source_name(Some(source_name.to_owned()));
        if self.entries.len() != program.functions.len() + 1
            || self.entries.iter().any(Option::is_none)
        {
            return Err(Error::new(format!(
                "{module}: incomplete generated body table"
            )));
        }
        program
            .with_generated_bodies(self.entries[0], &self.entries[1..])
            .map_err(|e| Error::new(e.to_string()))
    }
}

type GuestError = (
    String,
    Option<rustia_vm::error::ErrorLocation>,
    Option<(u32, u32)>,
    Option<usize>,
);
#[derive(Debug, PartialEq)]
struct Outcome {
    values: std::result::Result<values::Returns, GuestError>,
    instructions: u64,
    collections: u64,
    entered: BTreeSet<rustia_vm::AotBody>,
}

#[derive(Clone, Copy)]
enum EvidenceRequirement {
    Interpreter,
    PackagedAot,
    RuntimeGenerated,
}

fn observe(
    vm: &mut Vm,
    case: &Case<'_>,
    program: &Program,
    prelude: Option<&Program>,
    mode: AotExecutionMode,
    requirement: EvidenceRequirement,
) -> Result<(Outcome, usize, usize)> {
    vm.start_aot_evidence(mode);
    if let Some(p) = prelude {
        vm.run(p)
            .map_err(|e| Error::new(format!("harness prelude: {e}")))?;
    }
    let output = vm.run_evidence_values(program);
    let values = match output {
        Ok(values) => {
            let first = values.first().copied().unwrap_or_else(Value::nil);
            let string = vm
                .string_value_bytes(first)
                .map_err(|e| Error::new(e.to_string()))?;
            case.check_outcome(&Ok(RunOutput {
                value: first,
                string,
            }))?;
            Ok(values::observe(vm, &values)?)
        }
        Err(e) => {
            case.check_outcome(&Err(e.to_string()))?;
            Err((e.to_string(), e.location, e.span, e.pc))
        }
    };
    let evidence = vm.take_aot_evidence().unwrap();
    let packaged = evidence
        .bodies()
        .keys()
        .filter(|k| k.origin == AotCodeOrigin::Packaged && k.module == case.path)
        .count();
    let dynamic = evidence
        .bodies()
        .keys()
        .filter(|k| k.origin == AotCodeOrigin::RuntimeSupplied)
        .count();
    for module in std::iter::once(case.path).chain(prelude.map(|_| PRELUDE)) {
        if !evidence.bodies().keys().any(|k| {
            k.origin == AotCodeOrigin::Packaged && k.module == module && k.prototype.is_none()
        }) {
            return Err(Error::new(format!(
                "{module}: missing initializer evidence"
            )));
        }
    }
    match requirement {
        EvidenceRequirement::Interpreter => {
            if evidence
                .bodies()
                .values()
                .any(|counts| counts.generated > 0)
            {
                return Err(Error::new("generated code entered the interpreter control"));
            }
        }
        EvidenceRequirement::PackagedAot => evidence.require_packaged_aot().map_err(Error::new)?,
        EvidenceRequirement::RuntimeGenerated => {
            for body in evidence
                .bodies()
                .keys()
                .filter(|body| body.origin == AotCodeOrigin::Packaged)
            {
                evidence
                    .require_runtime_generated(&body.module, body.prototype)
                    .map_err(Error::new)?;
            }
        }
    }
    Ok((
        Outcome {
            values,
            instructions: vm.executed_instructions(),
            collections: vm.deterministic_collection_count(),
            entered: evidence.bodies().keys().cloned().collect(),
        },
        packaged,
        dynamic,
    ))
}

fn check(
    repo: &Path,
    case: &Case<'_>,
    artifact: &Artifact,
    mode: &str,
    phases: &ErrorPhases,
) -> Result<String> {
    let path = resolve_manifest_source_path(repo, case.path)?;
    let source = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    if ContentDigest::of_bytes(&source).to_string() != artifact.source_hash {
        return Err(Error::new("source changed after compilation"));
    }
    let source_name = path
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or(case.path);
    let reference = compile_fixture(&source, source_name, case.profile, optimize(mode)?);
    phases.check_frontend(case, &reference)?;
    if let Some(rejection) = artifact.rejection {
        if artifact.guest.is_some() || artifact.prelude.is_some() {
            return Err(Error::new(
                "frontend rejection has unexpected linked entries",
            ));
        }
        if reference.as_ref().err().map(String::as_str) != Some(rejection) {
            return Err(Error::new("frontend rejection did not reproduce"));
        }
        return Ok("expected-compile-rejection".into());
    }
    let reference = reference
        .map_err(Error::new)?
        .with_packaged_module(case.path);
    let prelude = conformance_prelude(case.path)
        .map_err(Error::new)?
        .map(|p| p.with_packaged_module(PRELUDE));
    let guest = artifact
        .guest
        .as_ref()
        .ok_or_else(|| Error::new("missing packaged module"))?;
    if bundled_program::encode(&reference).map_err(Error::new)? != guest.image {
        return Err(Error::new(
            "installed bytecode differs from the frozen frontend program",
        ));
    }
    let program = guest.install(case.path, source_name)?;
    let installed_prelude = artifact
        .prelude
        .as_ref()
        .map(|p| p.install(PRELUDE, "rustia-conformance-preamble"))
        .transpose()?;
    if prelude.is_some() != installed_prelude.is_some() {
        return Err(Error::new("missing or unexpected prelude"));
    }
    if let (Some(reference), Some(frozen)) = (&prelude, &artifact.prelude) {
        if bundled_program::encode(reference).map_err(Error::new)? != frozen.image {
            return Err(Error::new(
                "installed prelude differs from the privileged fixture setup",
            ));
        }
    }
    let expected = observe(
        &mut fixture_vm(case.profile, case.path),
        case,
        &reference,
        prelude.as_ref(),
        AotExecutionMode::InterpreterOnly,
        EvidenceRequirement::Interpreter,
    )
    .map_err(|e| Error::new(format!("interpreter reference: {e}")));
    let actual = observe(
        &mut fixture_vm(case.profile, case.path),
        case,
        &program,
        installed_prelude.as_ref(),
        AotExecutionMode::Enabled,
        EvidenceRequirement::PackagedAot,
    )
    .map_err(|e| Error::new(format!("linked generated candidate: {e}")));
    let (expected, actual) = match (expected, actual) {
        (Ok(expected), Ok(actual)) => (expected, actual),
        (Err(reference), Err(candidate)) => {
            return Err(Error::new(format!("{reference}; {candidate}")))
        }
        (Err(error), _) | (_, Err(error)) => return Err(error),
    };
    if actual != expected {
        return Err(Error::new(format!(
            "differential mismatch: reference {expected:?}; generated {actual:?}"
        )));
    }
    let paths = |outcome: &Outcome| {
        outcome
            .entered
            .iter()
            .filter(|body| body.origin == AotCodeOrigin::Packaged && body.module == case.path)
            .map(|body| {
                body.prototype
                    .map_or_else(|| "main".into(), |i| i.to_string())
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let expected_paths = paths(&expected.0);
    let executed_paths = paths(&actual.0);
    Ok(format!(
        "{}\texpected-paths={expected_paths}\texecuted-paths={executed_paths}\tinstalled={}\texecuted={}\truntime-supplied={}",
        if actual.0.values.is_err() {
            "expected-runtime-error"
        } else {
            "pass"
        },
        guest.entries.len(),
        actual.1,
        actual.2
    ))
}

/// Outcomes from comparing the interpreter with a runtime-generated corpus.
#[derive(Debug, Default)]
pub struct RuntimeCorpusReport {
    pub passed: usize,
    pub frontend_rejections: usize,
    pub failures: Vec<String>,
}

/// Run the pinned Luau fixtures against a runtime body linker.
///
/// Each linked program must retain the frontend's original bytecode. The
/// comparator requires runtime-generated entry for every executed frozen
/// fixture and prelude body and compares observable results and instruction
/// and collection counts. Guest-created source is tracked independently.
pub fn run_runtime_corpus(
    repo: &Path,
    mode: &str,
    select: Option<&str>,
    link: impl FnMut(Program) -> std::result::Result<Program, String>,
) -> Result<RuntimeCorpusReport> {
    let manifest = load_manifest_text(repo)?;
    let phases_path = repo.join("conformance/compiled-error-phases.tsv");
    let phases = fs::read_to_string(&phases_path).map_err(|e| Error::io(&phases_path, e))?;
    let refs_path = repo.join("conformance/REFS.tsv");
    let refs = fs::read_to_string(&refs_path).map_err(|e| Error::io(&refs_path, e))?;
    run_runtime_corpus_with_sources(
        [&manifest, &refs, &phases],
        mode,
        select,
        |manifest_path| {
            let path =
                resolve_manifest_source_path(repo, manifest_path).map_err(|e| e.to_string())?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(manifest_path)
                .to_owned();
            let bytes = fs::read(&path).map_err(|e| Error::io(&path, e).to_string())?;
            Ok((name, bytes))
        },
        link,
    )
}

/// Compare the interpreter and runtime-generated execution of the host
/// bytecode forms absent from the pinned Luau source corpus.
pub fn run_runtime_opcode_control(
    link: impl FnOnce(Program) -> std::result::Result<Program, String>,
) -> Result<[String; 2]> {
    edge::check_runtime(link)
}

/// Run the same runtime comparison when the host supplies fixture bytes.
///
/// Metadata is the pinned manifest, reference catalog, and error-phase table
/// in that order. The resolver receives the canonical manifest path.
pub fn run_runtime_corpus_with_sources(
    [manifest, refs, phases]: [&str; 3],
    mode: &str,
    select: Option<&str>,
    mut source: impl FnMut(&str) -> std::result::Result<(String, Vec<u8>), String>,
    mut link: impl FnMut(Program) -> std::result::Result<Program, String>,
) -> Result<RuntimeCorpusReport> {
    let opts = optimize(mode)?;
    let rows = parse_manifest_cases(manifest)?;
    let phases = ErrorPhases::parse(phases, &rows)?;
    let refs = parse_ref_catalog(refs)?;
    let mut report = RuntimeCorpusReport::default();
    for case in rows.iter().filter(|case| {
        case.oracle == OracleStatus::Luau0709 && select.is_none_or(|id| id == case.id)
    }) {
        let outcome = (|| {
            case.validate_metadata(&refs)?;
            let (source_name, source) = source(case.path).map_err(Error::new)?;
            let reference = compile_fixture(&source, &source_name, case.profile, opts);
            phases.check_frontend(case, &reference)?;
            let Ok(reference) = reference else {
                return Ok(false);
            };
            let reference = reference.with_packaged_module(case.path);
            let prelude = conformance_prelude(case.path)
                .map_err(Error::new)?
                .map(|program| program.with_packaged_module(PRELUDE));
            let mut attach = |program: &Program, label| -> Result<Program> {
                let candidate = link(program.clone())
                    .map_err(|error| Error::new(format!("{label} JIT admission: {error}")))?;
                let original = bundled_program::encode(program).map_err(Error::new)?;
                let installed = bundled_program::encode(&candidate).map_err(Error::new)?;
                if original != installed {
                    return Err(Error::new(format!("{label} JIT changed frozen bytecode")));
                }
                Ok(candidate)
            };
            let candidate = attach(&reference, "guest")?;
            let linked_prelude = prelude
                .as_ref()
                .map(|program| attach(program, "prelude"))
                .transpose()?;
            let expected = observe(
                &mut fixture_vm(case.profile, case.path),
                case,
                &reference,
                prelude.as_ref(),
                AotExecutionMode::InterpreterOnly,
                EvidenceRequirement::Interpreter,
            )
            .map_err(|error| Error::new(format!("interpreter: {error}")))?;
            let actual = observe(
                &mut fixture_vm(case.profile, case.path),
                case,
                &candidate,
                linked_prelude.as_ref(),
                AotExecutionMode::Enabled,
                EvidenceRequirement::RuntimeGenerated,
            )
            .map_err(|error| Error::new(format!("runtime-generated: {error}")))?;
            if expected != actual {
                return Err(Error::new(format!(
                    "differential mismatch: reference {expected:?}; generated {actual:?}"
                )));
            }
            Ok(true)
        })();
        match outcome {
            Ok(true) => report.passed += 1,
            Ok(false) => report.frontend_rejections += 1,
            Err(error) => report.failures.push(format!("{}: {error}", case.id)),
        }
    }
    if report.passed == 0 && report.frontend_rejections == 0 && report.failures.is_empty() {
        return Err(Error::new("no pinned Luau fixture matched the selection"));
    }
    Ok(report)
}

/// Entry of the statically linked shard binary, on a conformance-sized thread.
pub fn main(
    artifacts: &[Artifact],
    edge: Option<Frozen>,
    digest: &str,
    mode: &str,
    shard: usize,
    count: usize,
) {
    if let Err(e) = run_shard(artifacts, edge, digest, mode, shard, count) {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
fn run_shard(
    artifacts: &[Artifact],
    edge: Option<Frozen>,
    digest: &str,
    mode: &str,
    shard: usize,
    count: usize,
) -> Result<()> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let repo = arguments
        .first()
        .map(Path::new)
        .ok_or_else(|| Error::new("shard requires a repository path"))?;
    let select = arguments.get(1).and_then(|v| v.to_str());
    edge::check_shard(edge.as_ref(), mode, shard, count, select.is_some())?;
    let manifest = load_manifest_text(repo)?;
    if ContentDigest::of_bytes(manifest.as_bytes()).to_string() != digest {
        return Err(Error::new("manifest changed after compilation"));
    }
    let cases = parse_manifest_cases(&manifest)?;
    let phases = ErrorPhases::load(repo, &cases)?;
    let expected = cases
        .iter()
        .enumerate()
        .filter(|(i, c)| i % count == shard && c.oracle == OracleStatus::Luau0709)
        .map(|(i, _)| i);
    if !expected.eq(artifacts.iter().map(|a| a.index)) {
        return Err(Error::new(
            "shard does not cover the exact manifest partition",
        ));
    }
    let mut failures = 0;
    let mut matched = false;
    for artifact in artifacts {
        let case = &cases[artifact.index];
        if select.is_some_and(|s| s != case.id) {
            continue;
        }
        matched = true;
        eprintln!("running\t{mode}\t{}", case.id);
        match check(repo, case, artifact, mode, &phases) {
            Ok(status) => println!("case\t{mode}\t{}\t{status}", case.id),
            Err(e) => {
                eprintln!("FAIL\t{mode}\t{}\t{e}", case.id);
                failures += 1
            }
        }
    }
    if !matched && select.is_some() {
        return Err(Error::new("unknown case in requested shard"));
    }
    if failures > 0 {
        return Err(Error::new(format!("{failures} compiled fixture failures")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty(
        _: &mut rustia_vm::GeneratedFrame<'_, '_>,
        _: usize,
    ) -> rustia_vm::Result<rustia_vm::GeneratedExit> {
        Ok(rustia_vm::GeneratedExit::Return { first: 0, count: 0 })
    }

    #[test]
    fn runtime_error_fixture_cannot_pass_on_a_matching_frontend_rejection() {
        let repo = bundled_repository().unwrap();
        let manifest = load_manifest_text(&repo).unwrap();
        let cases = parse_manifest_cases(&manifest).unwrap();
        let phases = ErrorPhases::load(&repo, &cases).unwrap();
        let case = cases
            .iter()
            .find(|c| c.id == "luau-0-709.regression.builtin_expanded_insert_arity")
            .unwrap();
        let syntax_case = cases
            .iter()
            .find(|c| c.id == "p1.string.literal_raw_newline_error")
            .unwrap();
        for mode in ["default", "reachability-exact"] {
            let bad = compile_fixture(
                b"return type(1",
                case.path,
                case.profile,
                optimize(mode).unwrap(),
            );
            let diagnostic = bad.as_ref().unwrap_err();
            // This input would have passed the manifest's runtime substring ("arguments").
            case.check_outcome(&Err(diagnostic.clone())).unwrap();
            assert!(phases
                .check_frontend(case, &bad)
                .unwrap_err()
                .to_string()
                .contains("expected guest execution"));
            let valid = compile_fixture(
                b"error('Malformed string; did you forget to finish it?')",
                syntax_case.path,
                syntax_case.profile,
                optimize(mode).unwrap(),
            );
            assert!(valid.is_ok());
            assert!(phases
                .check_frontend(syntax_case, &valid)
                .unwrap_err()
                .to_string()
                .contains("expected frontend rejection"));
        }
    }

    #[test]
    fn frozen_program_preserves_nonidentity_logical_units_and_checks_their_shape() {
        let program = compile_fixture(
            b"return 7",
            "clock.luau",
            Profile::ReproducibleStandard,
            ExperimentalO2Options::default(),
        )
        .unwrap();
        let mut units = vec![1; program.main.code.len()];
        units[0] = 3;
        let schedule = rustia_vm::ProgramLogicalUnits::new(units, vec![]).unwrap();
        let scheduled = program.clone().with_logical_units(Some(schedule));
        let bytes = bundled_program::encode(&scheduled).unwrap();
        let restored = bundled_program::decode(&bytes, "clock.luau").unwrap();
        assert_eq!(restored.logical_units(), scheduled.logical_units());
        assert_eq!(bytes, bundled_program::encode(&restored).unwrap());
        let invalid = program.with_logical_units(Some(
            rustia_vm::ProgramLogicalUnits::new(vec![3], vec![]).unwrap(),
        ));
        assert!(
            bundled_program::decode(&bundled_program::encode(&invalid).unwrap(), "clock.luau")
                .is_err()
        );
    }

    #[test]
    fn omission_of_an_uncalled_body_and_a_forced_interpreter_entry_both_fail() {
        let source = b"local function unused() end; return 42";
        let case=Case::parse("aot.control\tcontrol\tcontrol.test\tReproducibleStandard\tluau-0.709\tnumber:42\tconformance/fixtures/test.luau",1).unwrap();
        let p = compile_fixture(
            source,
            "test.luau",
            case.profile,
            ExperimentalO2Options::default(),
        )
        .unwrap()
        .with_packaged_module(case.path);
        let image = bundled_program::encode(&p).unwrap().leak();
        let missing = Frozen {
            image,
            entries: &[Some(empty), None],
        }
        .install(case.path, "test.luau")
        .unwrap_err();
        assert!(missing
            .to_string()
            .contains("incomplete generated body table"));
        let gap = observe(
            &mut fixture_vm(case.profile, case.path),
            &case,
            &p,
            None,
            AotExecutionMode::InterpreterOnly,
            EvidenceRequirement::PackagedAot,
        )
        .unwrap_err();
        assert!(gap.to_string().contains("entered the interpreter"), "{gap}");
    }
}
