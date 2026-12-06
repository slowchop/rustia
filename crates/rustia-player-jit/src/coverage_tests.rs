use super::*;
use rustia_compiler::{aot_inventory::bodies, CompileOptions, ExperimentalO2Options};
use std::collections::BTreeSet;
use std::{fs, path::Path};

#[test]
fn pinned_corpus_inventory() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = fs::read_to_string(repo.join("conformance/MANIFEST.tsv")).unwrap();
    let mut inputs = [0; Opcode::ALL.len()];
    let mut counts = [0; 2];
    for (mode, optimizer) in [
        ("default", ExperimentalO2Options::default()),
        (
            "reachability-exact",
            ExperimentalO2Options::reachability_exact(),
        ),
    ] {
        for row in manifest
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let fields: Vec<_> = row.splitn(7, '\t').collect();
            let [id, _, _, _, "luau-0.709", _, path] = fields.as_slice() else {
                continue;
            };
            let source = fs::read(repo.join(path)).unwrap();
            let options = CompileOptions {
                experimental_o2: optimizer,
                ..CompileOptions::default()
            }
            .with_source_bytes(*path, &source);
            let Ok(chunk) = rustia_parser::parse_source_bytes(&source) else {
                println!("fixture\t{mode}\t{id}\tparser-rejected");
                continue;
            };
            let Ok(program) = rustia_compiler::compile_with_options(&chunk, options) else {
                println!("fixture\t{mode}\t{id}\tfrontend-rejected");
                continue;
            };
            let trace = trace_body(&program).ok();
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
                let verdict = match index {
                    _ if mode != "default" => "frontend-only",
                    None => "initializer-unsupported",
                    Some(i) if scalar && program.aot_body_len(i, None).is_some() => "scalar-input",
                    Some(_) if trace.is_some_and(|trace| std::ptr::eq(trace, body)) => {
                        if let Some((pc, op)) = body
                            .code
                            .iter()
                            .copied()
                            .enumerate()
                            .find(|&(_, instruction)| encode(instruction).is_err())
                            .map(|(pc, instruction)| (pc, instruction.op))
                        {
                            println!("rejection\t{mode}\t{id}\t{index:?}\t{pc}\t{op:?}");
                            "trace-opcode-unsupported"
                        } else {
                            "trace-input"
                        }
                    }
                    Some(_) => "trace-shape-unsupported",
                };
                println!("body\t{mode}\t{id}\t{index:?}\t{verdict}\t{opcodes:?}");
            }
        }
    }
    assert!(counts.iter().all(|&count| count > 0));
    for (opcode, count) in Opcode::ALL.into_iter().zip(inputs) {
        println!("opcode\t{opcode:?}\t{count}");
    }
}
