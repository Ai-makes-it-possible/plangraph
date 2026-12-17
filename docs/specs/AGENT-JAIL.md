# AGENT-JAIL

- plan_source: Accepted pipeline plan v1.1, §5 F6, §§7 and 12; MAP2 F6, keeper done criteria, R3 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (common F2/F6 base after CLAIM-IS-CONDITIONAL-ON-THE-APPROVED-SPEC-REVISION, LE-NATIVE-PUSH-CARGO-TRIM-HANDOFF and PIPELINE-LEGACY-REVIEW-LAUNCH; stack on the last integrated predecessor head if unlanded, under D-7251).
- card SHA-256: 1116f66303bf321c759df35e562a276647be0eeeaa604d3125c4a3a55ee3c28f
- tree SHA-256: c82672e44968e47df6bfdeb806f01109f4d3f537bb87b7ca7fb6319ebc7967bb
- evidence_after_deploy: Attach sanitized denial and positive-control rows per role, carrier, fresh start and resume on each supported launch profile.

## Objective

Enforce one documented filesystem sandbox policy per runnable agent role and prove each denial at the launched process boundary.

## Decision sources

R3 and main's `rust/pg-spawnd/src/card_sandbox.rs::check`, `adapter_scope.rs::scope_spawn`, `native_writer_sandbox.rs::writable_roots` and `rust/pg-jail/src/lib.rs::apply` confirm common early card refusal and separate runtime enforcement. The protected admission role, assigned checkout, exact approved input, role-scoped output and verified host profile determine the effective policy. Enumerate runnable roles from `rust/worker-core/src/hosts.rs::Role` and the spawner's role allowlist. Core names are implement, review, research, orchestrate and session. Map aliases and operation modes to the following capabilities:
- Implement/fix may read source and write the assigned checkout plus owned scratch and declared runtime outputs. Protected host temp/home and other worktrees are outside scope.
- Reviewer/check may read the bound checkout and tests, write only owned scratch, cache or evidence output, and cannot modify source or host state. Inline review admits no local tool process.
- Planner/research may read assigned input and write only the declared result area and owned scratch. Whole-host reads or arbitrary graph mutation require a separately authorized operation outside the seat.
- Orchestrate receives its bound plan and may use its own scratch and explicit result paths. Model-driven peer actions go through broker capability checks. Deny a direct write to another lane's state.
- Session gets its owned worktree and durable session state for its explicit role. The supervisor/runner receives its exact allowlisted operation. Deny access to another session's state and revalidate the pin on resume.
- An unclassified role refuses. Include each concrete role and alias in the table and denial suite.

## State and ownership

The launch owner resolves and pins a policy revision before carrier preparation, validates the running host's ability to apply it and passes only required descriptors and environment. The command envelope applies the role rules before any model process, including fallback and retries. All process descendants stay in the existing scope. Failure releases the current reservation and temporary input through its existing owner. Dry runs inspect the policy without opening worker access. Resume revalidates the recorded revision against current policy and refuses an unavailable or weakened host profile. No remote permission change is itself part of deployment.

## Call paths

Route local and placed launches through the existing jailed command boundary for OpenCode, Qoder, AGY and native Codex; verify wrapper, direct CLI, retry and resume through their normal launch paths. Apply at the Rust launch choke point reached by E09–E13 and E15–E18. Bind E22 foreground `hand-run` implement and `hand-run --review`, detached `--unit` and its `--unit-child` to the same admitted role envelope. Check before starting the unit and again inside the unit before opening protected files or spawning the program (`rust/pg-spawnd/src/hand_run.rs:60,89,160`). Bind fleet session fresh, restart and resume to the same envelope before `Command::new` (`rust/pg-spawnd/src/session/mod.rs:389`); re-resolve the stored policy pin and role at resumed launch. A raw argv, claimed role or user-provided environment grants no scope.

For E03–E08 and E21 require the pushed `PIPELINE-LEGACY-REVIEW-LAUNCH` head from the G0b inventory (`docs/specs/PIPELINE-REVIEW-CHOKE-POINTS.md:119`). Its Rust ingress must carry the authenticated role/checkout/prompt binding to this jail or return `scoped_launch_unavailable` before preparing inputs, starting a child or sending a remote request. That port owns retiring direct Python launch and library doors under `Python-Edit: D-7250` and gate changes under `Gate-Edit: D-7247`. Verify the installed legacy CLI/adapter and library callers cannot bypass the boundary. Main still selects the Python adapter (`rust/pg-spawnd/src/adapter.rs:79`, `src/plangraph/spawner/cli.py:285`). Reject an integrated base that lacks this port or still starts a scoped Python child. Verify E01–E02, E19–E20 and E23 reach the shared admitted boundary or return `scoped_launch_unavailable`. These are launch-scope denials and confer no approval. Do not modify vote/GO entry points. A6 retains the host-side push path and accepted exact head proof separate from the model child.

## Reuse

Use existing `pg-jail` for actual read/write mediation, scoped processes and the native environment allowlist. A6 owns the preflight backport from `81ce6ae55`. Reuse the preflight on that predecessor head and integrate the shared role policy against the existing CLI and launch module. The lab wrap uses the same native roots (`rust/pg-spawnd/src/native_writer_host.rs:265`); derive both launches from one admitted envelope and run both F2 and F6 denial suites before any paid adoption. Preflight alone supplies writer capability evidence; the real child must still use the sandbox. Continue using the current lab profile and role definitions. Any legacy path that must change is delegated to the predecessor Rust admission port; this packet contains no Python edits.

## Tests

- `hand_run_refuses_unbound_foreground_and_detached_before_child` exercises direct CLI, unit start and unit-child revalidation with a fake carrier and a protected sentinel. Unbound and stale policies cause zero worker access and zero carrier starts; admitted implement and review foreground and detached controls complete.
- `fleet_session_revalidates_jail_on_fresh_launch_and_resume` drives fresh, restart and resume through session CLI with its real launcher boundary. Assert missing/weakened policy and changed role refuse before any child access; keep an authorized resumed session control.
- `legacy_scoped_launch_never_falls_back_to_python` drives production legacy CLI/adapter and the retired E21 door via a fixture recorder. Require either verified jailed launch or `scoped_launch_unavailable`, with zero pre-refusal child, input or remote side effects.

- `each_role_denies_out_of_scope_operation` launches a synthetic process through the selected real sandbox and checks policy coverage of each runnable role. For writer test protected reads and positive checkout write. For reviewer/check test protected writes and scoped read. For research/planner test protected reads and declared output. Supervisor/runner uses only its assigned operation. Inline review starts no child.
- `each_carrier_keeps_scope_on_retry_and_resume` exercises OpenCode, Qoder and AGY adapters and native cold/resume launch with synthetic substrates. Host temp and home fixtures cannot be listed. Require separate tests for failed first launch, unavailable confinement, unexpected role, and unchanged allowed operation. No test touches a real host directory outside its scratch fixture.
- `native_preflight_refusal_starts_no_turn` uses the existing native preflight harness for a policy denial and A6 host publication control. Existing card refusal strings stay stable. Main lacks the common role policy and per-carrier tests.

## Non-goals

Third-party wrappers, deleting host leftovers, blanket network-control changes or selecting a new permissions authority.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test role_sandbox && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test native_writer_preflight && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd card_sandbox && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test hand_run && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test session_lifecycle && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test experiment_admission && cargo test --manifest-path rust/Cargo.toml -p pg-spawnd --test experiment_step_zero`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: LAB-PROFILE-NO-TRAINING-LEGS-AND-JAILED-WRITERS (common base and sandbox boundary; require both denial suites before paid use)
