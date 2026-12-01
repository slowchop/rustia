use rustia::{Result, RustiaBuilder};
rustia::bundles!(game_scripts);

fn main() -> Result<()> {
    let bundle = &game_scripts::ROUND;
    let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
    vm.insert_global("initial_score", 10)?;
    #[cfg(feature = "aot-evidence")]
    vm.start_aot_evidence(rustia::AotExecutionMode::Enabled);
    let values = bundle.run(&mut vm)?;
    let score = values[0].as_number(&vm)?.expect("round score");
    let award = values[1].as_function(&vm)?.expect("award function");
    let (points, trailing): (f64, Option<f64>) = award.call(&mut vm, 4)?;
    assert_eq!(values.len(), 3);
    assert!(values[2].is_nil(&vm)? && trailing.is_none());
    #[cfg(feature = "aot-evidence")]
    vm.take_aot_evidence().unwrap().require_packaged_aot()?;
    println!(
        "round score={score} award={points} results={}",
        values.len()
    );
    Ok(())
}

#[cfg(all(test, feature = "aot-evidence"))]
mod tests {
    use super::*;
    use rustia::AotExecutionMode::{Enabled, InterpreterOnly};

    #[test]
    fn compiled_error_after_a_helper_points_to_the_callers_source_line() -> Result<()> {
        let bundle = &game_scripts::ROUND;
        let mut observations = Vec::new();
        for mode in [Enabled, InterpreterOnly] {
            let mut vm = RustiaBuilder::standard().aot_bundle(bundle).build()?;
            vm.insert_global("initial_score", true)?;
            vm.start_aot_evidence(mode);
            let error = bundle.run(&mut vm).unwrap_err();
            let location = error.source_location().expect("arithmetic error location");
            assert!(location.source.ends_with("round.luau"));
            assert_eq!(location.line, 21);
            observations.push((error.to_string(), location.source.to_owned(), location.line));
            let evidence = vm.take_aot_evidence().unwrap();
            if mode == Enabled {
                evidence.require_packaged_aot()?;
            }
            vm.insert_global("initial_score", 10)?;
            assert_eq!(bundle.run(&mut vm)?[0].as_number(&vm)?, Some(22.));
        }
        assert_eq!(observations[0], observations[1]);
        Ok(())
    }

    #[test]
    fn generated_chunk_and_reference_agree_through_return_and_reentry() -> Result<()> {
        let bundle = &game_scripts::ROUND;
        let mut native = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        let mut reference = RustiaBuilder::standard().aot_bundle(bundle).build()?;
        for (vm, mode) in [(&mut native, Enabled), (&mut reference, InterpreterOnly)] {
            vm.insert_global("initial_score", 10)?;
            vm.start_aot_evidence(mode);
            for count in 0..3 {
                vm.insert_global("result_count", count)?;
                let values = bundle.run(vm)?;
                match count {
                    0 => assert!(values.is_empty()),
                    1 => {
                        assert_eq!(values.len(), 1);
                        assert!(values[0].is_nil(vm)?);
                    }
                    _ => {
                        assert_eq!(values.len(), 3);
                        assert_eq!(values[0].as_number(vm)?, Some(22.0));
                        assert!(values[2].is_nil(vm)?);
                        let award = values[1].as_function(vm)?.unwrap();
                        // Bundle globals belong to this installation.
                        vm.globals()?.set_live(vm, "round_award", &values[1])?;
                        assert_eq!(
                            vm.eval::<i64>("return getfenv(round_award).round_score")?,
                            22
                        );
                        let arg = vm.load("return -3").eval_live()?;
                        let result = award.call_values(vm, &[arg])?;
                        assert_eq!(result.len(), 2);
                        assert_eq!(result[0].as_number(vm)?, Some(0.0));
                        assert!(result[1].is_nil(vm)?);
                    }
                }
            }
            let evidence = vm.take_aot_evidence().unwrap();
            let bodies: Vec<_> = evidence.bodies().filter(|body| body.packaged).collect();
            assert_eq!(bodies.len(), 2, "only the initializer and award should run");
            assert!(bodies.iter().any(|body| body.prototype.is_none()));
            assert!(bodies.iter().any(|body| body.prototype.is_some()));
            match mode {
                Enabled => evidence.require_packaged_aot()?,
                InterpreterOnly => assert!(bodies
                    .iter()
                    .all(|body| body.generated == 0 && body.interpreted > 0)),
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "aot-evidence"))]
mod data_tests;
