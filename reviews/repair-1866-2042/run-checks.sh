#!/usr/bin/env bash
set -uo pipefail

evidence_dir=$(cd -- "$(dirname -- "$0")" && pwd)
cd -- "$evidence_dir/../../rust" || exit 1
steps="$evidence_dir/checks.steps"
overall=0
trap 'printf "%s\n" "$overall" > "$evidence_dir/checks.rc"' EXIT
cargo_toolchain=$1
export PATH="$(dirname -- "$cargo_toolchain"):$PATH"

run_step() {
    local label=$1 step_rc
    shift
    local log="$evidence_dir/$label.log"
    printf '%s %s\n' "$label" "$*"
    nice -n 10 timeout 540 "$cargo_toolchain" "$@" > "$log" 2>&1
    step_rc=$?
    printf '%s rc=%s %s\n' "$label" "$step_rc" "$log" | tee -a "$steps"
    rg 'test result:|Finished |^error' "$log" | tee -a "$steps" || true
    if (( step_rc != 0 )); then
        overall=1
    fi
}

if ! awk -v cores="$(nproc)" '$1 / cores < 1.5 { good=1 } END { exit !good }' /proc/loadavg; then
    printf '%s\n' 'load per core is at or above 1.5' | tee -a "$steps"
    overall=1
    exit "$overall"
fi

run_step check check --offline --locked -p plangraph-cli --lib --bin plangraph --test work_places_setup
if (( overall == 0 )); then
    run_step setup-unit test --offline --locked -p plangraph-cli --lib setup::work_places::
    run_step setup-integration test --offline --locked -p plangraph-cli --test work_places_setup
    run_step clippy clippy --offline --locked -p plangraph-cli --lib --bin plangraph --test work_places_setup -- -D warnings
else
    printf '%s\n' 'setup-unit skipped after check failure' 'setup-integration skipped after check failure' 'clippy skipped after check failure' >> "$steps"
fi
run_step executable-guard test --offline --locked -p pg-worker-core --test executable_fixtures
if (( overall == 0 )); then
    if rg -q '^test result: ok\. [1-9][0-9]* passed;' "$evidence_dir/setup-unit.log" \
        && rg -q '^test result: ok\. [1-9][0-9]* passed;' "$evidence_dir/setup-integration.log" \
        && rg -q '^test result: ok\. [1-9][0-9]* passed;' "$evidence_dir/executable-guard.log"; then
        printf '%s\n' 'All focused checks green. Source ready for role commit.' | tee -a "$steps"
    else
        printf '%s\n' 'A test selector reported no passing tests.' | tee -a "$steps"
        overall=1
    fi
fi
exit "$overall"
