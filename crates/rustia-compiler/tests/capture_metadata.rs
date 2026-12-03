//! Capture names describe lexical slots without changing executable captures.
use rustia_compiler::{compile_with_options, BuiltinEnvironment, CompileOptions};
use rustia_parser::parse_source;
use rustia_vm::vm::ClosureCaptureBinding;
use rustia_vm::{
    bytecode::UpvalueDescriptor, Function, Profile, Program, RetainedValue, Value, Vm,
};

fn compile(source: &str) -> Program {
    compile_with_options(
        &parse_source(source).unwrap(),
        CompileOptions::default().with_source("captures.luau", source),
    )
    .unwrap()
}

fn named<'a>(program: &'a Program, name: &str) -> &'a Function {
    program
        .functions
        .iter()
        .find(|function| function.debug_name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("missing function {name}"))
}

fn assert_result(program: &Program, expected: f64) {
    for profile in [
        Profile::ReproducibleStandard,
        Profile::DeterministicSim,
        Profile::LuauCompat,
        Profile::Puc51Compat,
    ] {
        let mut vm = Vm::new(profile);
        assert_eq!(vm.run(program).unwrap().as_number(), Some(expected));
    }
    for function in std::iter::once(&program.main).chain(&program.functions) {
        assert_eq!(function.upvalues.len(), function.upvalue_names.len());
    }
}

#[test]
fn names_cover_mutable_cells_and_direct_immutable_captures() {
    let program = compile(
        "local function make(start, step)\n local count = start\n local function advance() count += step return count end\n return advance\nend\nlocal f = make(1, 2) f() return f()",
    );
    let advance = named(&program, "advance");
    assert_eq!(advance.upvalue_names, ["count", "step"]);
    assert!(matches!(
        advance.upvalues.as_slice(),
        [
            UpvalueDescriptor::ParentLocal(_),
            UpvalueDescriptor::ParentLocalValue(_)
        ]
    ));
    assert_eq!(program.source_name.as_deref(), Some("captures.luau"));
    assert_eq!(advance.debug_line_defined, Some(3));
    assert_result(&program, 5.0);
}

#[test]
fn transitive_captures_keep_names_even_without_parent_reads() {
    let program = compile(
        "local count, step = 1, 2\nlocal function outer()\n local function advance() count += step return count end\n return advance\nend\nlocal f = outer() f() return f()",
    );
    let outer = named(&program, "outer");
    let advance = named(&program, "advance");
    assert_eq!(outer.upvalue_names, ["count", "step"]);
    assert_eq!(advance.upvalue_names, ["count", "step"]);
    assert!(matches!(
        outer.upvalues.as_slice(),
        [
            UpvalueDescriptor::ParentLocal(_),
            UpvalueDescriptor::ParentLocalValue(_)
        ]
    ));
    assert!(matches!(
        advance.upvalues.as_slice(),
        [
            UpvalueDescriptor::ParentUpvalue(0),
            UpvalueDescriptor::ParentUpvalueValue(1)
        ]
    ));
    assert_result(&program, 5.0);
}

#[test]
fn shadowed_names_remain_attached_to_distinct_lexical_slots() {
    let program = compile(
        "local value = 11\nlocal function first() return value end\nlocal second\ndo\n local value = 29\n local function second_value() return value end second = second_value\nend\nreturn first() * 100 + second()",
    );
    let first = named(&program, "first");
    let second = named(&program, "second_value");
    assert_eq!(first.upvalue_names, ["value"]);
    assert_eq!(second.upvalue_names, ["value"]);
    assert_ne!(first.upvalues, second.upvalues);
    assert_result(&program, 1129.0);
}

#[test]
fn capture_order_follows_descriptor_order_after_source_reordering() {
    for (expression, names) in [
        ("left + right", ["left", "right"]),
        ("right + left", ["right", "left"]),
    ] {
        let source = format!(
            "local left, right = 4, 9 local function sum() return {expression} end return sum()"
        );
        let program = compile(&source);
        let sum = named(&program, "sum");
        assert_eq!(sum.upvalue_names, names);
        for (index, name) in names.into_iter().enumerate() {
            assert_eq!(sum.upvalue_name(index), Some(name));
        }
        assert_result(&program, 13.0);
    }
}

#[test]
fn detached_chunk_compilation_restores_parent_capture_names() {
    let source = "local x = 4 local function before() return x end local loaded = (loadstring('local y = 8 return function() return y end')) local function after() return x end return before() + after() + loaded()()";
    let program = compile_with_options(
        &parse_source(source).unwrap(),
        CompileOptions {
            builtins: BuiltinEnvironment::LuauConformance,
            ..CompileOptions::default()
        }
        .with_source("detached.luau", source),
    )
    .unwrap();
    assert_eq!(named(&program, "before").upvalue_names, ["x"]);
    assert_eq!(named(&program, "after").upvalue_names, ["x"]);
    assert!(program
        .functions
        .iter()
        .any(|function| function.upvalue_names == ["y"]));
    assert_result(&program, 16.0);
}

#[test]
fn stripping_capture_names_keeps_execution_and_instruction_accounting() {
    let program = compile(
        "local count = 2 local function make(step) return function() count += step return count end end local a, b = make(3), make(7) a() b() return a()",
    );
    let mut stripped = program.clone();
    stripped.main.upvalue_names.clear();
    for function in &mut stripped.functions {
        function.upvalue_names.clear();
    }
    for profile in [
        Profile::ReproducibleStandard,
        Profile::DeterministicSim,
        Profile::LuauCompat,
        Profile::Puc51Compat,
    ] {
        let mut named_vm = Vm::new(profile);
        let mut stripped_vm = Vm::new(profile);
        assert_eq!(named_vm.run(&program).unwrap().as_number(), Some(15.0));
        assert_eq!(stripped_vm.run(&stripped).unwrap().as_number(), Some(15.0));
        assert_eq!(
            named_vm.executed_instructions(),
            stripped_vm.executed_instructions()
        );
    }
}

#[test]
fn branch_restoration_reuses_the_same_lexical_capture() {
    let program = compile("local state={} local function update(run) if run then state.helper=function() return 3 end end return state end update(true) return update(false).helper()");
    assert_eq!(named(&program, "update").upvalue_names, ["state"]);
    assert_result(&program, 3.0);
}

#[test]
fn transitive_branch_capture_and_later_reads_share_one_descriptor() {
    let program = compile("local count=1 local function outer(run) if run then local function bump() count+=2 return count end bump() end local function peek() return count end return peek end local a=outer(true) local b=outer(false) return a()*10+b()");
    assert_eq!(named(&program, "outer").upvalue_names, ["count"]);
    assert_eq!(named(&program, "bump").upvalue_names, ["count"]);
    assert_eq!(named(&program, "peek").upvalue_names, ["count"]);
    assert_result(&program, 33.0);
}

#[test]
fn repeated_scoped_reads_do_not_exhaust_the_distinct_upvalue_limit() {
    let mut source = String::from("local count=0 local function bump(run) ");
    for _ in 0..300 {
        source.push_str("if run then count+=1 end ");
    }
    source.push_str("return count end return bump(true)");
    let program = compile(&source);
    assert_eq!(named(&program, "bump").upvalue_names, ["count"]);
    assert_result(&program, 300.0);
}

fn retained_installer(vm: &mut Vm, source: &str) -> RetainedValue {
    let mut program = compile(source);
    program.diagnostic_source =
        rustia_vm::diagnostic::SourceSnapshot::copy_with_limit(source.as_bytes(), 4096);
    let installer = vm.run(&program).unwrap();
    vm.retain_value(installer).unwrap()
}

fn invoke(vm: &mut Vm, closure: &RetainedValue, args: &[Value]) -> Vec<Value> {
    let value = closure.value(vm).unwrap();
    vm.call_retained_function(value, args).unwrap()
}

#[test]
fn live_closure_uses_candidate_code_and_preserves_independent_and_shared_captures() {
    let source = r#"local installer_runs = 0
        local function install(step)
            installer_runs += 1
            local count = 10
            local function make()
                return function()
                    count += step
                    return count + installer_runs * 1000
                end
            end
            return make()
        end
        return install"#;
    let mut old_vm = Vm::new(Profile::LuauCompat);
    let old_installer = retained_installer(&mut old_vm, source);
    let first = invoke(&mut old_vm, &old_installer, &[Value::number(3.0)])[0];
    let first = old_vm.retain_value(first).unwrap();
    assert_eq!(
        invoke(&mut old_vm, &first, &[])[0].as_number(),
        Some(1013.0)
    );
    let site = old_vm
        .retained_closure_site(&old_installer, &first)
        .unwrap();
    let old_count = old_vm
        .retained_function_capture(&first, 0)
        .unwrap()
        .unwrap()
        .value;
    assert_eq!(old_count.value(&old_vm).unwrap().as_number(), Some(13.0));

    let mut vm = Vm::new(Profile::LuauCompat);
    let revised = source.replace("count += step", "count += step * 2");
    let installer = retained_installer(&mut vm, &revised);
    let count = vm.retain_value(Value::number(13.0)).unwrap();
    let step = vm.retain_value(Value::number(3.0)).unwrap();
    let installer_runs = vm
        .retained_function_capture(&installer, 0)
        .unwrap()
        .unwrap()
        .value;
    let bindings = [
        ClosureCaptureBinding::Value(&count),
        ClosureCaptureBinding::Value(&step),
        ClosureCaptureBinding::ShareCell {
            function: &installer,
            index: 0,
        },
    ];
    let a = vm
        .restore_retained_closure(&installer, &site, &bindings)
        .unwrap();
    let b = vm
        .restore_retained_closure(&installer, &site, &bindings)
        .unwrap();
    let c = vm
        .restore_retained_closure(
            &installer,
            &site,
            &[
                ClosureCaptureBinding::ShareCell {
                    function: &a,
                    index: 0,
                },
                ClosureCaptureBinding::Value(&step),
                ClosureCaptureBinding::ShareCell {
                    function: &installer,
                    index: 0,
                },
            ],
        )
        .unwrap();
    assert!(vm.retained_captures_share_cell((&a, 0), (&c, 0)).unwrap());
    assert!(!vm.retained_captures_share_cell((&a, 0), (&b, 0)).unwrap());
    assert_eq!(invoke(&mut vm, &a, &[])[0].as_number(), Some(19.0));
    assert_eq!(invoke(&mut vm, &c, &[])[0].as_number(), Some(25.0));
    assert_eq!(invoke(&mut vm, &b, &[])[0].as_number(), Some(19.0));
    assert_eq!(installer_runs.value(&vm).unwrap().as_number(), Some(0.0));
    assert!(vm
        .restore_retained_closure(
            &installer,
            &site,
            &[
                ClosureCaptureBinding::Value(&old_count),
                ClosureCaptureBinding::Value(&step),
                ClosureCaptureBinding::ShareCell {
                    function: &installer,
                    index: 0
                },
            ]
        )
        .is_err());
}

#[test]
fn same_line_sibling_sites_remain_distinct_and_reject_an_ambiguous_edit() {
    let source = "return function() return function() return 7 end, function() return 9 end end";
    let mut old_vm = Vm::new(Profile::LuauCompat);
    let installer = retained_installer(&mut old_vm, source);
    let children = invoke(&mut old_vm, &installer, &[]);
    let left = old_vm.retain_value(children[0]).unwrap();
    let right = old_vm.retain_value(children[1]).unwrap();
    let left_site = old_vm.retained_closure_site(&installer, &left).unwrap();
    let right_site = old_vm.retained_closure_site(&installer, &right).unwrap();

    let mut vm = Vm::new(Profile::LuauCompat);
    let installer = retained_installer(&mut vm, source);
    let left = vm
        .restore_retained_closure(&installer, &left_site, &[])
        .unwrap();
    let right = vm
        .restore_retained_closure(&installer, &right_site, &[])
        .unwrap();
    assert_eq!(invoke(&mut vm, &left, &[])[0].as_number(), Some(7.0));
    assert_eq!(invoke(&mut vm, &right, &[])[0].as_number(), Some(9.0));

    let moved_source = format!(
        "local ignored = 55\nreturn function() local extra = function(_arg) return 55 end\n{}",
        source.strip_prefix("return function() ").unwrap()
    );
    let moved = retained_installer(&mut vm, &moved_source);
    let left = vm
        .restore_retained_closure(&moved, &left_site, &[])
        .unwrap();
    let right = vm
        .restore_retained_closure(&moved, &right_site, &[])
        .unwrap();
    assert_eq!(invoke(&mut vm, &left, &[])[0].as_number(), Some(7.0));
    assert_eq!(invoke(&mut vm, &right, &[])[0].as_number(), Some(9.0));

    let reordered = retained_installer(
        &mut vm,
        "return function() return function() return 9 end, function() return 7 end end",
    );
    assert!(vm
        .restore_retained_closure(&reordered, &left_site, &[])
        .is_err());

    let changed = retained_installer(&mut vm, &source.replace("9", "11"));
    assert!(vm
        .restore_retained_closure(&changed, &left_site, &[])
        .is_err());
    assert!(vm
        .restore_retained_closure(&changed, &right_site, &[])
        .is_err());
}
