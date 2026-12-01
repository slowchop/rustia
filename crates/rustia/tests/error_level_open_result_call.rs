//! `error(message, level)` must report the selected caller's line whatever
//! shape that caller's pending call has. A call whose results are left open
//! (the last item of a table constructor, the last argument of another call,
//! a `return f()` tail) is compiled differently from a fixed-result call.
use rustia::{Profile, RustiaBuilder};

fn profiles() -> [Profile; 4] {
    [
        Profile::LuauCompat,
        Profile::ReproducibleStandard,
        Profile::DeterministicSim,
        Profile::Puc51Compat,
    ]
}

/// `f` is two frames above `error`, so level 3 selects the line that calls `f`.
const PRELUDE: &str = "\
local function fail(message)
    error(message, 3)
end
function f()
    fail('bad')
end
function g(...)
    return ...
end";

fn message_for(profile: Profile, user: &str) -> String {
    let mut vm = RustiaBuilder::standard().profile(profile).build().unwrap();
    vm.load(PRELUDE).source_name("prelude.luau").exec().unwrap();
    let source = format!("local ok, e = pcall(function()\n{user}\nend)\nreturn e");
    vm.load(&source).source_name("user.luau").eval().unwrap()
}

#[test]
fn error_level_reports_the_caller_line_for_every_call_shape() {
    let cases = [
        ("last table item", "local t = { f() }"),
        ("only item of a table call argument", "local t = g{ f() }"),
        ("last table item after others", "local t = { 1, 2, f() }"),
        ("middle table item", "local t = { 1, f(), 2 }"),
        ("last call argument", "local v = g(f())"),
        ("fixed-result call argument", "local v = g(f(), 1)"),
        ("statement call", "f()"),
        ("local assignment", "local v = f()"),
        (
            "vararg call as last table item",
            "local t = (function(...) return { f(...) } end)(1)",
        ),
        ("open return", "local v = (function() return 1, f() end)()"),
        (
            "vararg open return",
            "local v = (function(...) return f(...) end)(1)",
        ),
        (
            "vararg open return after a value",
            "local v = (function(...) return 1, f(...) end)(1)",
        ),
    ];
    for profile in profiles() {
        for (name, user) in cases {
            assert_eq!(
                message_for(profile, user),
                "user.luau:2: bad",
                "{profile:?}: {name}: {user}"
            );
        }
    }
}

#[test]
fn uncaught_error_level_reports_the_caller_line_for_a_last_table_item() {
    for profile in profiles() {
        let mut vm = RustiaBuilder::standard().profile(profile).build().unwrap();
        vm.load(PRELUDE).source_name("prelude.luau").exec().unwrap();
        let error = vm
            .load("-- user marker\nlocal t = { f() }")
            .source_name("user.luau")
            .exec()
            .unwrap_err();
        assert!(
            error.to_string().contains("user.luau:2:"),
            "{profile:?}: {error}"
        );
    }
}

/// `debug.traceback` starts at the function that calls it, whether that call
/// has fixed results or is an open-result `return debug.traceback(...)`.
#[test]
fn traceback_starts_at_its_caller_for_every_call_shape() {
    let cases = [
        "function named(...)\nreturn debug.traceback(...)\nend\nreturn named()",
        "function named(a)\nreturn debug.traceback(a)\nend\nreturn named()",
        "function named(...)\nlocal s = debug.traceback(...)\nreturn s\nend\nreturn named()",
        "function named(...)\nlocal t = { debug.traceback(...) }\nreturn t[1]\nend\nreturn named()",
    ];
    for profile in profiles() {
        for source in cases {
            let mut vm = RustiaBuilder::standard().profile(profile).build().unwrap();
            let traceback: String = vm.load(source).source_name("user.luau").eval().unwrap();
            assert!(
                traceback.starts_with("user.luau:2 function named\n"),
                "{profile:?}: {source}: {traceback:?}"
            );
        }
    }
}

#[test]
fn live_traceback_pairing_matches_luau_call_sites_and_function_names() {
    let source = "local function leaf()\nreturn debug.traceback('cross')\nend\nlocal function bridge()\nreturn leaf()\nend\nreturn bridge()";
    for profile in profiles() {
        let mut vm = RustiaBuilder::standard().profile(profile).build().unwrap();
        let trace: String = vm.load(source).source_name("trace.luau").eval().unwrap();
        assert_eq!(
            trace,
            "cross\ntrace.luau:2 function leaf\ntrace.luau:5 function bridge\ntrace.luau:7\n",
            "{profile:?}"
        );
    }
}

#[test]
fn resumed_debug_info_keeps_the_calling_function_in_its_coroutine() {
    for profile in profiles() {
        let mut vm = RustiaBuilder::standard().profile(profile).build().unwrap();
        vm.exec(
            r#"
            local function inner()
                coroutine.yield(debug.info(2, "n"))
                return debug.info(2, "n")
            end
            local function outer()
                local name = inner()
                return name
            end
            local thread = coroutine.create(outer)
            for i = 1, 2 do
                local ok, name = coroutine.resume(thread)
                assert(ok and name == "outer")
            end
        "#,
        )
        .unwrap();
    }
}
