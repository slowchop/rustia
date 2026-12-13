use crate::{portable, CompileError};
use rustia_vm::Program;
use std::path::PathBuf;

#[test]
#[ignore = "runs the strict pinned Luau corpus through the portable executor"]
fn strict_portable_corpus() {
    #[cfg(target_os = "ios")]
    verify_device_network_control();

    strict_corpus_on_conformance_stack("portable", portable::compile_program_bodies);
}

pub(crate) fn strict_corpus_on_conformance_stack(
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
        .unwrap_or_else(corpus_root);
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

fn corpus_root() -> PathBuf {
    if cfg!(target_os = "ios") {
        return std::env::current_exe()
            .expect("resolve the installed test executable")
            .parent()
            .expect("resolve the installed test bundle")
            .join("corpus");
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[cfg(target_os = "ios")]
#[test]
fn portable_runtime_opcode_control_covers_host_bytecode() {
    let [interpreted, generated] =
        rustia_conformance::compiled_corpus::run_runtime_opcode_control(|program| {
            portable::compile_program_bodies(program, 256 * 1024).map_err(|error| error.to_string())
        })
        .unwrap();
    println!("portable: interpreter={interpreted}; generated={generated}");
}

#[cfg(target_os = "ios")]
fn verify_device_network_control() {
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;

    let endpoint = std::env::var_os("RUSTIA_TEST_ENDPOINT");
    let expected = std::env::var_os("RUSTIA_EXPECT_REACHABLE");
    let (endpoint, expected) = match (endpoint.as_deref(), expected.as_deref()) {
        (None, None) => return,
        (Some(endpoint), Some(expected)) => (endpoint, expected),
        _ => panic!("set both RUSTIA_TEST_ENDPOINT and RUSTIA_EXPECT_REACHABLE"),
    };
    let endpoint: SocketAddr = endpoint
        .to_str()
        .expect("read the network control endpoint")
        .parse()
        .expect("parse the network control endpoint");
    let expected = match expected.to_str() {
        Some("0") => false,
        Some("1") => true,
        _ => panic!("set RUSTIA_EXPECT_REACHABLE to 0 or 1"),
    };
    let reachable = TcpStream::connect_timeout(&endpoint, Duration::from_secs(2)).is_ok();
    println!(
        "network control: {}",
        if reachable { "reachable" } else { "blocked" }
    );
    assert_eq!(reachable, expected, "device network control mismatch");
}
