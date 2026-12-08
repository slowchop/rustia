# Public source correctness CI

The [active CI](../workflows/ci.yml) and [differential fuzz workflow](../workflows/error-fuzz.yml)
run on standard GitHub-hosted runners. The [selected profile](../../design/public-source-profile.json)
is `public-hosted`. GitHub reads the workflows under `.github/workflows/`. The
copies in this directory let the source-profile validator detect inventory drift.
The `state: private-rehearsal` field dates from the original rehearsal.
`correctness_ci` selects the active runners. `visibility_authorized: false` keeps
repository visibility changes outside the authority of this file.

| Trigger | Required execution |
| --- | --- |
| Repository becomes public (`public`) | Both workflows run the required inventory against the default-branch commit. |
| Pull request | Both workflows check the proposed change. External fork runs require maintainer approval. |
| Push to `main` | CI runs the preflight, platform and browser checks. |
| Manual dispatch | CI can also exercise Windows native and real Firefox. The fuzz workflow can run a longer campaign. |

The separate [Quick](../workflows/quick.yml) and
[Bulk](../workflows/bulk.yml) workflows are dispatch-only. Both bind the
controller's typed inputs into stable run titles, use read-only hosted runners
and verify the exact requested checkout before candidate commands. Quick runs
the canonical early partition from protected `main`. Bulk runs
[staged correctness](../workflows/staged-correctness.yml). Quick and the
dependency audit run in parallel. Both must pass before the portable and
differential checks start. The eight portable builds run up to four at a time.
The full corpus, optimized corpus, and WebKit run in separate jobs alongside
the other full checks. A failed gate skips later validation. The final Bulk
check requires every stage to pass. Pull requests also run the source
workflows above.

The required checks use standard Ubuntu and macOS VMs. They cover the preflight
stages and aggregate, eight target builds, native Linux and macOS, Node/V8,
headless WebKit, the browser embedding example and differential smoke. Windows
uses the standard hosted Windows VM on dispatch. Those correctness jobs have read-only source
access, pinned actions and checkout credentials disabled. Keep private runner
groups and benchmark infrastructure outside this repository. Native Intel Mac
and remote Safari execution are still open platform acceptance items.

The public launch completed all 16 required jobs on `e54fd4e`. Run
`node tools/check-workflows.js` to verify the configuration locally.
The [launch record](../../design/public-source-activation.md) links both runs.

## Create a GitHub release

After all six crates are on crates.io and a maintainer has authorized the
GitHub release, open **Actions → Rustia GitHub release → Run workflow** on
`main`. Enter the published version without `v` and the full Git commit SHA.
The input commit can be on a release branch. The workflow runs the release
tooling from `main`.

The read-only job checks that every version is present and unyanked, then
matches each archive to the registry checksum and the clean input commit.
The write job creates `v<version>` and the GitHub release. It reuses a matching
tag or an existing published release. A tag pointing elsewhere fails without
being moved. An existing draft needs a maintainer to review it separately.
SemVer prerelease versions are marked as GitHub prereleases. Package uploads
remain a separate step.
