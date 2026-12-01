# Luau 0.709 upstream tests

Rustia targets [Luau 0.709](https://github.com/luau-lang/luau/tree/b968ef742741bb2b703afc3b3c53f06608c87481). The upstream code is [MIT-licensed](LICENSE.txt).

## Runtime scripts

All 49 scripts in [tests/conformance](tests/conformance) are copied verbatim and run through the Rustia
conformance harness. [PROVENANCE.tsv](PROVENANCE.tsv) identifies the upstream test for each script.

### Official runtime results

The [execution receipt](oracle-results.tsv) lists each source digest, the C++ test case, its completed script runs in each upstream mode, and Rustia’s stored expectation. A completion means the official harness resumed the script, ran its host continuations, and checked the returned `"OK"`. The release interpreter completed 47 distinct scripts in 64 runs. With upstream code generation enabled, all 49 completed in 71 runs. The complete unfiltered C++ test executable passed all 235 cases in each mode on Arm64 macOS.

`native.luau` and `native_types.luau` require a supported native code generator. Their interpreter-only C++ cases return before loading the scripts. The debugger case and the interrupt-inspection variant of `basic.luau` explicitly disable code generation even in the codegen run. Some vector, userdata and native cases rerun the script with several compiler settings. The receipt includes every completed subcase under its C++ case name.

Use the release build of upstream commit `b968ef742741bb2b703afc3b3c53f06608c87481`, vector width 3, and a supported codegen host. The verifier checks the exact selectors from both provenance TSVs. It verifies the file bytes and the post-resume assertion on each selected script. The C++ harness applies its fixture settings over the flags-off baseline, including `LuauStacklessPcall` for Errors and PCall and explicit type instantiation syntax for its own test.

```sh
cmake -S "$LUAU_SOURCE" -B "$LUAU_BUILD" -DCMAKE_BUILD_TYPE=Release -DLUAU_BUILD_TESTS=ON
cmake --build "$LUAU_BUILD" --target Luau.Conformance
python3 tools/check-luau-conformance-oracle.py "$LUAU_BUILD/Luau.Conformance"
```

The C++ runs also exercise code outside the Luau scripts. Examples include debugger stepping, interrupt inspection, allocator blocking, C++ exception capture after the script returns, and upvalue inspection during a yield. Rustia runs the same script bytes with its own host setup. Its breakpoint and allocator-blocking shims are no-ops, and its CYield prelude supplies guest implementations of the C continuations. The upstream release build leaves `limitedstack` unset, exercising the release-only stack checks. Rustia’s normal debug harness sets it, and its release harness exercises those checks separately. The Rustia manifest checks an exact `string:OK` on 13 whole scripts and a successful run on 36. Its reduced fixtures have their own stored expectations. A reduced fixture’s C++ selector identifies its upstream source case. [Rustia harness coverage](../../COVERAGE.md)

## Parser tests

The [case inventory](parser-cases.tsv) records every test declaration in the pinned
[Parser.test.cpp](https://github.com/luau-lang/luau/blob/b968ef742741bb2b703afc3b3c53f06608c87481/tests/Parser.test.cpp).
There are 235 declarations. Two pairs share a name, so each entry also gives its upstream line.

| Coverage at the #35 audit | Entries | What the evidence column tells you |
| --- | ---: | --- |
| Existing | 12 | Which earlier Rustia test already checks the applicable behavior. |
| Ported | 189 | Which test adds or strengthens a check. One upstream case can contain several programs or assertions. |
| Outside | 34 | Why the upstream behavior has no equivalent in Rustia, such as declaration-file analysis or C++ arena allocation. |

A row can mix public behavior and upstream internals. Rustia returns its first diagnostic, for example.
The inventory identifies where a port checks that error while Luau also returns a partial tree or later errors.
Rustia checks ordinary loop control and vararg use at compilation. The corresponding rows cite compiler tests.

Run the Rustia assertions with `cargo test --locked -p rustia-parser --test luau_0709`. The same inputs
also run through the pinned Luau compiler in hosted CI. That comparison checks which programs are accepted.
The Rust assertions check the values, tree shapes, source spans and diagnostics listed in the inventory.
The reference compiler enables Luau's explicit type argument syntax to match Rustia. Run the comparison with
`cargo test --locked --manifest-path fuzz/Cargo.toml --features oracle --test upstream_parser`.

## Lexer tests

The [lexer inventory](lexer-cases.tsv) maps all 28 declarations in the pinned
[Lexer.test.cpp](https://github.com/luau-lang/luau/blob/b968ef742741bb2b703afc3b3c53f06608c87481/tests/Lexer.test.cpp).
Two names each appear twice upstream. Their line numbers distinguish string cases from comment cases.
Twelve had coverage for their applicable behavior before this audit. Sixteen gained new or stronger checks.
The tests use every upstream input, including the twelve with prior coverage.

The [lexer tests](../../../crates/rustia-lexer/tests/luau_0709.rs) compare token order, decoded bytes,
source spans and EOF. Rustia skips complete comments and returns a vector of tokens. Luau also exposes
comment tokens, quote style, delimiter depth and a streaming lookahead cursor.
The [interpolation tests](../../../crates/rustia-parser/tests/luau0709/lexer_interpolation.rs) check
literal sections, embedded expressions and the first error. Luau's additional recovery tokens have
no equivalent in Rustia.

Run the direct ports with `cargo test --locked -p rustia-lexer --test luau_0709`. Interpolated strings
are handled by the parser. Run those six ports with
`cargo test --locked -p rustia-parser --test luau_0709 lexer_interpolation`. They also run in the
shared pinned-compiler comparison described above.

## Compiler tests

The [compiler inventory](compiler-cases.tsv) lists all 200 declarations in the pinned
[Compiler.test.cpp](https://github.com/luau-lang/luau/blob/b968ef742741bb2b703afc3b3c53f06608c87481/tests/Compiler.test.cpp).
At this audit, 19 already had coverage, 138 gained tests, and 43 are outside this comparison. Examples include serialized instruction numbers, configurable recursion
limits, and four-component vectors. Each row explains what its evidence covers.

Many upstream cases inspect bytecode for a script that never runs in the C++ test. Rustia uses its own
bytecode. The [executable adaptations](../../../fuzz/tests/compiler0709) supply concrete inputs, replace
host-only objects with small guest fixtures, and return what a script can observe. Examples check which
calls run, what a closure captures, which line a callback reports, and how many values a call returns.

Hosted CI executes each adapted chunk in Rustia and Luau 0.709 with the reference compiler at optimization
levels 1 and 2 (scripts with an explicit optimization directive retain it). The harness compares the full sequence of primitive results, including nils and binary
strings. Compile-time errors are checked separately. One test records an allowed identity difference
when Luau reuses a function object and Rustia creates a fresh one.

Run `cargo test --locked --manifest-path fuzz/Cargo.toml --features oracle --test upstream_compiler`.
