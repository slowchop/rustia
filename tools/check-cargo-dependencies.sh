#!/usr/bin/env bash
set -euo pipefail

policy_root=$(cd "$(dirname "$0")/.." && pwd -P)
candidate=$(cd "${1:?Usage: check-cargo-dependencies.sh CANDIDATE}" && pwd -P)
policy="$policy_root/deny.toml"
lockfiles=$(git -C "$candidate" ls-files -- Cargo.lock ':(glob)**/Cargo.lock')
test -f "$candidate/Cargo.lock"

# cargo-deny searches above each manifest for supplemental license exceptions.
# Only the protected policy may grant exceptions.
while IFS= read -r lockfile; do
    manifest_dir=$(dirname "$candidate/$lockfile")
    while [[ "$manifest_dir" == "$candidate" || "$manifest_dir" == "$candidate/"* ]]; do
        for file in deny.exceptions.toml .deny.exceptions.toml .cargo/deny.exceptions.toml; do
            if [[ -e "$manifest_dir/$file" || -L "$manifest_dir/$file" ]]; then
                printf 'Candidate-supplied license exceptions are unsupported: %s/%s\n' "$manifest_dir" "$file" >&2
                exit 1
            fi
        done
        manifest_dir=${manifest_dir%/*}
    done
done <<< "$lockfiles"

cargo deny fetch --config "$policy" db

while IFS= read -r lockfile; do
    printf '\nChecking %s\n' "$lockfile"
    manifest="$(dirname "$candidate/$lockfile")/Cargo.toml"
    deny=(cargo deny --locked --manifest-path "$manifest")
    checks=(check --config "$policy" --disable-fetch)

    if [[ "$lockfile" == Cargo.lock ]]; then
        "${deny[@]}" --features rustia/aot,rustia/send --exclude-dev "${checks[@]}" advisories
    elif [[ "$lockfile" != bench/wasm/adapter-runner/Cargo.lock ]]; then
        "${deny[@]}" --exclude-dev "${checks[@]}" advisories
    fi

    # Keep optional engine and test advisories visible without blocking regular
    # builds on those backlogs. License and scanner errors still fail the job.
    report=("${checks[@]}" -W vulnerability -W unsound -W unmaintained -W notice licenses advisories)
    if [[ "$lockfile" == Cargo.lock ]]; then
        # These two benchmark features select mutually exclusive mlua backends.
        "${deny[@]}" --features rustia/aot-evidence,rustia/send,rustia-build/dev-native,rustia-conformance/compiled-corpus,script-bench-harness/all-engines "${report[@]}"
        "${deny[@]}" --features script-bench-harness/mlua-lua54 "${report[@]}"
    else
        "${deny[@]}" --all-features "${report[@]}"
    fi
done <<< "$lockfiles"
