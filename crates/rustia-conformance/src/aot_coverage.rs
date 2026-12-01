//! Measure the pinned corpus at the compiler input and at the VM execution boundary.
use super::{
    compile_fixture, conformance_prelude, execute_fixture, fixture_vm, load_manifest_text,
    load_ref_catalog, parse_manifest_cases, resolve_manifest_source_path, Case, Error, Expect,
    OracleStatus, Result, RunOutput,
};
use rustia_compiler::{aot_inventory::bodies, source_bundle::ContentDigest, ExperimentalO2Options};
use rustia_vm::{error::ErrorKind, AotCodeOrigin, AotEvidence, AotExecutionMode, Opcode, Program};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::Path;

/// The summary is the small reviewable baseline. The detailed TSV describes
/// each fixture, every compiled body and the actual VM observations by origin.
pub struct Coverage {
    pub summary: String,
    pub detail: String,
}

const PRELUDE: &str = "@rustia/conformance-prelude";
struct ModeTotals<'a> {
    phases: &'a super::error_phases::ErrorPhases,
    opcodes: Vec<usize>,
    initializers: usize,
    harness_initializers: usize,
    prototypes: usize,
    uncalled: usize,
    dynamic_cases: usize,
    inputs: String,
}

/// Compile each in-scope manifest row with the same frontend and harness policy
/// as the conformance runner. An interpreter entry by any packaged body is a
/// visible strict gap, including e.g. a module that raises an expected error.
pub fn measure(repo: &Path, detailed: bool) -> Result<Coverage> {
    let refs = load_ref_catalog(repo)?;
    let manifest = load_manifest_text(repo)?;
    let cases = parse_manifest_cases(&manifest)?;
    let phases = super::error_phases::ErrorPhases::load(repo, &cases)?;
    let manifest_digest = ContentDigest::of_bytes(manifest.as_bytes());
    let mut coverage = Coverage {
        summary: format!(
            "format\trustia-aot-corpus-v2\nharness-limitedstack\t{}\n",
            super::luau_conformance_limited_stack()
        ),
        detail: String::new(),
    };
    for (mode, options) in [
        ("default", ExperimentalO2Options::default()),
        (
            "reachability-exact",
            ExperimentalO2Options::reachability_exact(),
        ),
    ] {
        let mut counts = BTreeMap::<&str, usize>::new();
        let mut totals = ModeTotals {
            phases: &phases,
            opcodes: vec![0; Opcode::ALL.len()],
            initializers: 0,
            harness_initializers: 0,
            prototypes: 0,
            uncalled: 0,
            dynamic_cases: 0,
            inputs: format!("manifest\t{manifest_digest}\n"),
        };
        for case in &cases {
            case.validate_metadata(&refs)?;
            let status = match case.oracle {
                OracleStatus::Luau0709 => classify(
                    case,
                    repo,
                    mode,
                    options,
                    &mut totals,
                    detailed,
                    &mut coverage.detail,
                )?,
                OracleStatus::PucLua515 => "outside-puc51",
                OracleStatus::RustiaOnly => "outside-rustia-only",
                OracleStatus::PendingOracle => "pending-oracle",
                OracleStatus::PendingImpl => "pending-implementation",
            };
            *counts.entry(status).or_default() += 1;
            writeln!(
                totals.inputs,
                "{}\t{}\t{:?}\t{status}",
                case.id, case.path, case.profile
            )
            .unwrap();
            if detailed {
                writeln!(
                    coverage.detail,
                    "case\t{mode}\t{}\t{}\t{:?}\t{status}",
                    case.id, case.path, case.profile
                )
                .unwrap();
            }
        }
        writeln!(coverage.summary, "fixtures\t{mode}\t{}", cases.len()).unwrap();
        for (status, count) in counts {
            writeln!(
                coverage.summary,
                "classification\t{mode}\t{status}\t{count}"
            )
            .unwrap();
        }
        writeln!(
            coverage.summary,
            "input-sha256\t{mode}\t{}",
            ContentDigest::of_bytes(totals.inputs.as_bytes())
        )
        .unwrap();
        writeln!(
            coverage.summary,
            "packaged-initializers\t{mode}\t{}",
            totals.initializers
        )
        .unwrap();
        writeln!(
            coverage.summary,
            "harness-initializers\t{mode}\t{}",
            totals.harness_initializers
        )
        .unwrap();
        writeln!(
            coverage.summary,
            "packaged-prototypes\t{mode}\t{}",
            totals.prototypes
        )
        .unwrap();
        writeln!(
            coverage.summary,
            "uncalled-packaged-prototypes\t{mode}\t{}",
            totals.uncalled
        )
        .unwrap();
        writeln!(
            coverage.summary,
            "fixtures-executing-runtime-source\t{mode}\t{}",
            totals.dynamic_cases
        )
        .unwrap();
        let present = totals.opcodes.iter().filter(|n| **n > 0).count();
        writeln!(
            coverage.summary,
            "opcode-coverage\t{mode}\t{present}\t{}",
            Opcode::ALL.len()
        )
        .unwrap();
        let mut absent = Vec::new();
        for (opcode, count) in Opcode::ALL.into_iter().zip(totals.opcodes) {
            if count == 0 {
                absent.push(format!("{opcode:?}"));
            }
            if detailed {
                writeln!(coverage.detail, "opcode\t{mode}\t{opcode:?}\t{count}").unwrap();
            }
        }
        writeln!(
            coverage.summary,
            "opcodes-without-corpus-input\t{mode}\t{}",
            absent.join(",")
        )
        .unwrap();
    }
    Ok(coverage)
}

fn classify(
    case: &Case<'_>,
    repo: &Path,
    mode: &str,
    options: ExperimentalO2Options,
    totals: &mut ModeTotals<'_>,
    detailed: bool,
    detail: &mut String,
) -> Result<&'static str> {
    let path = resolve_manifest_source_path(repo, case.path)?;
    let source = fs::read(&path).map_err(|error| Error::io(&path, error))?;
    writeln!(
        totals.inputs,
        "source\t{}",
        ContentDigest::of_bytes(&source)
    )
    .unwrap();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(case.path);
    let frontend = compile_fixture(&source, name, case.profile, options);
    totals.phases.check_frontend(case, &frontend)?;
    let program = match frontend {
        Ok(program) => program.with_packaged_module(case.path),
        Err(_) => return Ok("expected-compile-rejection"),
    };
    let prelude = conformance_prelude(case.path)
        .map_err(Error::new)?
        .map(|p| p.with_packaged_module(PRELUDE));
    let reference = observe(
        case,
        &program,
        prelude.as_ref(),
        AotExecutionMode::InterpreterOnly,
    )?;
    let candidate = observe(case, &program, prelude.as_ref(), AotExecutionMode::Enabled)?;
    case.check_outcome(&reference.outcome)?;
    case.check_outcome(&candidate.outcome)?;
    if reference.clock != candidate.clock
        || reference.policy_error != candidate.policy_error
        || !same_outcome(&reference.outcome, &candidate.outcome)
    {
        return Err(Error::new(format!(
            "{}: AOT-enabled result or instruction clock differs from interpreter-only execution",
            case.id
        )));
    }
    let off = &reference.evidence;
    let enabled = &candidate.evidence;
    if off.bodies().values().any(|c| c.generated != 0) {
        return Err(Error::new(format!(
            "{}: generated code ran in interpreter-only mode",
            case.id
        )));
    }
    let exercised = enabled
        .bodies()
        .keys()
        .filter(|b| b.origin == AotCodeOrigin::Packaged && b.module == case.path)
        .map(|body| body.prototype)
        .collect::<std::collections::BTreeSet<_>>();
    if !exercised.contains(&None) {
        return Err(Error::new(format!(
            "{}: missing fixture initializer execution evidence",
            case.id
        )));
    }
    if prelude.is_some() {
        for evidence in [off, enabled] {
            if !evidence.bodies().keys().any(|body| {
                body.origin == AotCodeOrigin::Packaged
                    && body.module == PRELUDE
                    && body.prototype.is_none()
            }) {
                return Err(Error::new(format!(
                    "{}: missing harness initializer execution evidence",
                    case.id
                )));
            }
        }
        totals.harness_initializers += 1;
    }
    totals.initializers += 1;
    totals.prototypes += program.functions.len();
    totals.dynamic_cases += usize::from(
        enabled
            .bodies()
            .keys()
            .any(|body| body.origin == AotCodeOrigin::RuntimeSupplied),
    );
    for (prototype, function) in bodies(&program) {
        let id = body_id(prototype);
        let called = exercised.contains(&prototype.map(|i| i as u32));
        totals.uncalled += usize::from(prototype.is_some() && !called);
        write!(totals.inputs, "{id}:").unwrap();
        for step in &function.code {
            totals.opcodes[step.op as usize] += 1;
            write!(totals.inputs, "{},", step.op as u8).unwrap();
        }
        totals.inputs.push('\n');
        if detailed {
            write!(detail, "input\t{mode}\t{}\t{id}\t{called}\t", case.id).unwrap();
            for (pc, step) in function.code.iter().enumerate() {
                if pc > 0 {
                    detail.push(',');
                }
                write!(detail, "{:?}", step.op).unwrap();
            }
            detail.push('\n');
        }
    }
    if detailed {
        for (lane, evidence) in [("off", off), ("enabled", enabled)] {
            for (body, counts) in evidence.bodies() {
                writeln!(
                    detail,
                    "execution\t{mode}\t{}\t{lane}\t{}\t{:?}\t{}\t{}\t{}",
                    case.id,
                    match body.origin {
                        AotCodeOrigin::Packaged if body.module == PRELUDE => "Harness",
                        AotCodeOrigin::Packaged => "Packaged",
                        AotCodeOrigin::RuntimeSupplied => "RuntimeSupplied",
                    },
                    body.module,
                    body_id(body.prototype.map(|i| i as usize)),
                    counts.generated,
                    counts.interpreted
                )
                .unwrap();
            }
        }
    }
    // The fixture initializer was observed above. Every packaged guest entry,
    // including imports, must have run generated code. The host-injected prelude
    // has a reserved packaged key that a guest-assigned chunk name cannot forge.
    let strict = enabled.bodies().iter().all(|(body, counts)| {
        body.origin != AotCodeOrigin::Packaged
            || body.module == PRELUDE
            || (counts.generated > 0 && counts.interpreted == 0)
    });
    if candidate.policy_error {
        return Ok(if strict {
            "strict-pass/host-policy"
        } else {
            "strict-gap/host-policy"
        });
    }
    Ok(match (strict, &case.expect) {
        (false, Expect::ErrorContains(_)) => "strict-gap/runtime-error",
        (false, _) => "strict-gap/valid",
        (true, Expect::ErrorContains(_)) => "strict-pass/runtime-error",
        (true, _) => "strict-pass/valid",
    })
}

fn body_id(prototype: Option<usize>) -> String {
    prototype.map_or_else(|| "initializer".to_owned(), |i| i.to_string())
}

struct Observation {
    outcome: std::result::Result<RunOutput, String>,
    clock: u64,
    policy_error: bool,
    evidence: AotEvidence,
}

fn observe(
    case: &Case<'_>,
    program: &Program,
    prelude: Option<&Program>,
    mode: AotExecutionMode,
) -> Result<Observation> {
    let mut vm = fixture_vm(case.profile, case.path);
    vm.start_aot_evidence(mode);
    if let Some(prelude) = prelude {
        vm.run(prelude)
            .map_err(|e| Error::new(format!("{}: fixture prelude: {e}", case.id)))?;
    }
    let output = execute_fixture(&mut vm, program);
    let receipt = vm
        .take_aot_evidence()
        .ok_or_else(|| Error::new("VM lost its AOT observation window"))?;
    let policy_error = output.as_ref().is_err_and(|err| {
        matches!(
            &err.kind,
            ErrorKind::CapabilityRemoved { .. }
                | ErrorKind::HardenedLeafViolation { .. }
                | ErrorKind::GuestEnvironmentSealed
                | ErrorKind::HostDispatcherUnavailable
                | ErrorKind::HostResourceExhausted { .. }
        )
    });
    Ok(Observation {
        outcome: output.map_err(|error| error.to_string()),
        clock: vm.executed_instructions(),
        policy_error,
        evidence: receipt,
    })
}

fn same_outcome(
    reference: &std::result::Result<RunOutput, String>,
    candidate: &std::result::Result<RunOutput, String>,
) -> bool {
    match (reference, candidate) {
        (Err(left), Err(right)) => left == right,
        (Ok(left), Ok(right)) => {
            left.value.kind() == right.value.kind()
                && left.value.as_bool() == right.value.as_bool()
                && left.value.as_number().map(f64::to_bits)
                    == right.value.as_number().map(f64::to_bits)
                && left.string == right.string
        }
        _ => false,
    }
}
