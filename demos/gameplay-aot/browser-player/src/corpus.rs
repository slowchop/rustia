//! Browser host for the strict, pinned differential oracle.
use super::{bind_corpus_body, wasm, CompiledBody, Step};
use rustia_compiler::source_bundle::ContentDigest;
use rustia_conformance::compiled_corpus::run_runtime_corpus_with_sources;
use rustia_vm::{
    vm::generated::{RuntimeGeneratedBody, RuntimeStep},
    Program,
};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

const MANIFEST: &str = include_str!("../../../../conformance/MANIFEST.tsv");
const REFS: &str = include_str!("../../../../conformance/REFS.tsv");
const PHASES: &str = include_str!("../../../../conformance/compiled-error-phases.tsv");
const DIGESTS: &str = include_str!(concat!(env!("OUT_DIR"), "/fixture-digests.tsv"));

#[wasm_bindgen]
pub fn corpus_manifest() -> String {
    MANIFEST.to_owned()
}

#[wasm_bindgen]
pub fn run_corpus_case(
    mode: &str,
    id: &str,
    path: &str,
    bytes: Vec<u8>,
) -> Result<String, JsValue> {
    let digest = ContentDigest::of_bytes(&bytes).to_string();
    if !DIGESTS
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .any(|(fixture, expected)| fixture == path && expected == digest)
    {
        return Err(JsValue::from_str("fixture source digest mismatch"));
    }
    let mut bytes = Some(bytes);
    let report = run_runtime_corpus_with_sources(
        [MANIFEST, REFS, PHASES],
        mode,
        Some(id),
        |expected| {
            if path != expected {
                return Err(format!("expected {expected}, received {path}"));
            }
            let name = expected.rsplit('/').next().unwrap_or(expected);
            bytes
                .take()
                .map(|bytes| (name.to_owned(), bytes))
                .ok_or_else(|| "fixture source requested twice".into())
        },
        link,
    )
    .map_err(|error| JsValue::from_str(&error.to_string()))?;
    match (
        report.passed,
        report.frontend_rejections,
        report.failures.as_slice(),
    ) {
        (1, 0, []) => Ok("pass".into()),
        (0, 1, []) => Ok("frontend-rejection".into()),
        (_, _, failures) => Err(JsValue::from_str(&failures.join("\n"))),
    }
}

fn link(program: Program) -> Result<Program, String> {
    let compile = |function| -> Result<RuntimeGeneratedBody, String> {
        let bytes = wasm::compile_body(function).map_err(|error| error.to_string())?;
        let body = CompiledBody(bind_corpus_body(bytes).map_err(|error| format!("{error:?}"))?);
        Ok(Arc::new(move |frame, pc| {
            body.drive(pc, |pc, operands| {
                frame
                    .execute_runtime_instruction(pc, operands)
                    .map(|step| match step {
                        RuntimeStep::Next => Step::Next,
                        RuntimeStep::Branch => Step::Branch,
                        RuntimeStep::Exit(value) => Step::Exit(value),
                    })
            })
            .unwrap_or_else(|| Err(frame.invalid_pc(pc)))
        }))
    };
    let main = compile(&program.main)?;
    let functions = program
        .functions
        .iter()
        .map(|function| compile(function).map(Some))
        .collect::<Result<_, _>>()?;
    program
        .with_runtime_generated_bodies(Some(main), functions)
        .map_err(|error| error.to_string())
}

#[wasm_bindgen]
pub fn run_opcode_control() -> Result<String, JsValue> {
    let [interpreted, generated] =
        rustia_conformance::compiled_corpus::run_runtime_opcode_control(link)
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
    Ok(format!("interpreter={interpreted}; generated={generated}"))
}
