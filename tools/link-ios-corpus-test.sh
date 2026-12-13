#!/bin/bash
# Cargo linker shim for the iOS rustia-player-jit library test executable.
set -eu

test_executable=false
previous=
for argument in "$@"; do
    if [[ "$previous" == -o && "$argument" == */deps/rustia_player_jit-* ]]; then
        test_executable=true
        break
    fi
    previous="$argument"
done

if "$test_executable"; then
    script_dir="$(cd "$(dirname "$0")" && pwd)"
    exec xcrun --sdk iphoneos clang "$@" "$script_dir/ios-corpus-test-host.m" \
        -fobjc-arc -framework UIKit -framework Foundation \
        -Wl,-alias,_main,_rustia_test_main -Wl,-e,_rustia_ios_host_main
fi

exec xcrun --sdk iphoneos clang "$@"
