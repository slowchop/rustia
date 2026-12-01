#![cfg(feature = "aot-evidence")]

use rustia::{AotExecutionMode, Result, RustiaBuilder};
rustia::bundles!(scripts);

#[test]
fn generated_libraries_agree_on_return_values_mutations_and_binary_strings() -> Result<()> {
    let bundle = &scripts::LIBRARY;
    let mut comparator_counts = Vec::new();
    for mode in [AotExecutionMode::Enabled, AotExecutionMode::InterpreterOnly] {
        let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        vm.start_aot_evidence(mode);
        let results = bundle.run(&mut vm)?;
        assert_eq!(results.len(), 10);
        assert_eq!(results[0].as_number(&vm)?, Some(10.));
        assert_eq!(
            results[1].string_bytes(&mut vm)?.as_deref(),
            Some(&b"a:zb"[..])
        );
        assert_eq!(
            results[2].string_bytes(&mut vm)?.as_deref(),
            Some(&b"b\0ab\0a"[..])
        );
        assert_eq!(
            results[3].string_bytes(&mut vm)?.as_deref(),
            Some(&b"z"[..])
        );
        assert_eq!(results[4].as_number(&vm)?, Some(98.));
        assert_eq!(
            results[5].string_bytes(&mut vm)?.as_deref(),
            Some(&b"1,2,3,4"[..])
        );
        let comparisons = results[6].as_number(&vm)?.unwrap();
        assert!(comparisons > 0.);
        comparator_counts.push(comparisons);
        assert_eq!(results[7].as_number(&vm)?, Some(9.));
        assert_eq!(results[8].as_number(&vm)?, Some(1.));
        assert_eq!(results[9].as_number(&vm)?, Some(1.));
        let report = vm.take_aot_evidence().unwrap();
        assert_eq!(
            report.bodies().filter(|body| body.packaged).count(),
            4,
            "initializer, sort comparator and both userdata metamethods"
        );
        match mode {
            AotExecutionMode::Enabled => report.require_packaged_aot()?,
            AotExecutionMode::InterpreterOnly => assert!(report
                .bodies()
                .any(|body| body.packaged && body.generated == 0 && body.interpreted > 0)),
        }
    }
    assert_eq!(comparator_counts[0], comparator_counts[1]);
    Ok(())
}
