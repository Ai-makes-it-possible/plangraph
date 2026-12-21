# LE-CHATGPT-MAIN-CANNOT-START-WRITERS-INSIDE-ITS-OWN-SANDBOX

Route attended writer requests to the existing host-side spawner

- plan_source. Supplied plangraph item brief, sb14-1102, ordered 2026-12-21 at 12.33 UTC.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 9a8aa6ffc42831f36b64061e4b0dd4ff1ad1cd1f3fe05c029cb03df74640627a
- tree SHA-256. e3863232535766df9fd8db21bd88f7009e23e4d7140af34ed4adf8dd5058ad79
- evidence_after_deploy. From the attended caller submit one normal writer request for the authorized workstation guest. Record its host-side native-tools sandbox result, accepted run ID, bound worktree, first commit and recorded refusal for an unavailable service.

## Objective

Let chatgpt-main start a normal sandboxed native writer through the authorized host spawner and retain its first-commit proof.

## Decision sources

D-5845, D-7046, D-7047, D-7088 and rule 3.110(4) are the supplied authority references. `rust/pg-spawnd/src/native_writer_tools.rs::snapshot` probes native tooling in its process context. `rust/pg-spawnd/src/tools.rs::call_tool_with_host` is an existing dispatcher boundary. The incident's service wrapper paths are external to this checkout. Changes there require their owner's release. Use the normal authenticated spawner protocol and its existing launch permissions.

## State and ownership

The attended caller owns request submission and an idempotent request identity. The registered spawner owns admission, tool probing, launch, native sandbox and run records. Require the same card, caller identity, host allowlist, workspace scope and writer admission checks as a stock request. A refused/unknown launch never falls back to a local invocation. Retry only through ordinary run-record readback and authorized requests. Report the selected host and sandbox result without user or machine paths.

## Call paths

E1. Use the existing service request path for the writer launch, selecting the registered guest through active placement. Where the designated client path currently forks its own local spawner, route the authorized request through the configured service endpoint at the external wrapper's existing dispatch boundary. The external attended wrapper consumes the documented command or tool contract. The spawner runs its usual fail-closed native sandbox preflight before allocating the worktree. E2. Bind the returned run and first-commit evidence to the original request at readback.

- E1. Authorized host-side writer admission.
- E2. Run and first-commit readback.

## Reuse

Use `rust/pg-spawnd/src/tools.rs::dispatch`, the existing host-side writer launch and sandbox preflight, and the tests in `rust/pg-spawnd/tests/native_tools.rs`. Keep account permissions and the writer and orchestrator sandbox policies as configured.

## Tests

- X1. E1, new. `rust/pg-spawnd/tests/native_tools.rs`, Cargo target `native_tools::host_spawner_probes_before_admitting_attended_writer`. Covers B1. Use a service fixture and a local execution sentinel. Assert the selected service owns probe and launch, valid auth yields the run, and an unavailable or unauthorized service creates no run or local attempt.

## Non-goals

A generic command relay, new caller privileges and changing Codex sandbox settings are outside this spec.

## Acceptance

Run the targeted integration test. Then verify an authorized service readback reports sandbox_ok=true and the admitted writer produces its first commit on the named worktree.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The authorized service owns the sandbox probe and applies ordinary writer admission. | X1 |
| B2 | E2 | The run and its first commit bind back to the attended request. | Judged operational readback in evidence_after_deploy. |

## Questions

- Which registered spawner endpoint does the external attended wrapper already reach? Option A (default) would use its authenticated spawner service route and have the host owner wire the wrapper. Option B would request a separately managed spawner service deployment with the same admission contract. Record its owner and path before release.
