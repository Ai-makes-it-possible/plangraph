# STABILITY-W1-TYPED-STAGE-OUTCOMES-AND-INFRA-RETRY

- plan_source. Supplied item contract in spec batch sb6. November 27 stability plan and its reviewed correction. SHA-256 of the supplied title c975adf400d08d9c1deb42a27fe7d4aa44d9942828de2657511b8bc899412a0b
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 962f320bab360bb6e5dc45710183e427a411b9fb3b862b8a2bfcd19da2ee3239
- tree SHA-256. 37dae648aebbdc7791857f612b602863b3dd7479d82578f5072f0b3fd7c7c450
- evidence_after_deploy. Over seven covered days with at least 30 native runs, report daily landable heads per admitted run and zero no_commit or weak_verdict terminals caused by infrastructure.

## Objective

Record typed native stage outcomes and preserve the first actionable cause while allowing one same-head transient retry.

## Decision sources

Define success and these failure classes at each native producer: transient infrastructure (slot or lease busy, provider 429 with reset, eligible review family unavailable), permanent setup (sandbox, interop, missing tool), cancellation, stale base, a change finding, and scope request. Native writer currently infers check causes from output markers in native_writer.rs::infra_cause and retries through fast_checks_through_infra. review_round collapses failures into its last reason. Preserve structured codes from producers, classify once at the boundary, and keep mixed infrastructure/change results truthful. Only change and approved scope can cause a writer turn.

## State and ownership

Persist a stage, candidate head, attempt ordinal, typed reason, bounded redacted diagnostic, private log reference and any deadline/reset reason before transition. Capture the first actionable cause once and preserve later chronology. An eligible transient stage gets at most one retry on the exact same committed head across restart, subject to wait and quota evidence. Reconcile a lost push acknowledgement with exact ref evidence before a retry; an unknown write consumes no second unconditional push. On cancellation, stale base, permanent setup or exhausted transient retry, keep the original cause and existing lease/stage compensation. A queued wait or a confirmed provider retry budget does not manufacture a writer change finding.

## Call paths

- E1. Apply outcomes in native_writer.rs::run, run_resume, run_recheck and their common lifecycle and finish path, using native_writer_stage.rs as the single record boundary.
- E2. Map local and remote check statuses and push results in their drivers. Retry one proven infrastructure failure on the same head with existing slot, quota and cancellation hooks.
- E3. Use structured review receipt and exact-head deferral in review_round. Feed terminal history to attempt_outcome.rs::project with explicit unknown for older records without typed fields.

## Reuse

Reuse native stage timing, run record IO, private log paths, exact-head admission and preexisting quota/deferral machinery. Route seat fallthrough in W4 is a different operation from retrying the native stage. Order edits to the shared review files explicitly.

Keep native_writer.rs net non-increasing. Move retry disposition and record handling into native_writer_stage.rs before expanding the stage flow. Coordinate shared review producer code with W4.

## Tests

- X1. E1, changed. cargo target pg_spawnd::native_stages_retry_only_one_transient_on_the_same_head. Asserts B1's result. Driver fake emits each stage type and verifies one same-head retry for transient, only change and scope enter a writer turn, and the first cause survives a later error and process restart.
- X2. E2, changed. cargo target pg_spawnd::native_push_reconciles_unknown_ack_before_retry. Asserts B2's result. An acknowledged or provably completed push is not repeated; a genuine transient with no completed update may retry once if the head remains pinned.
- X3. E3, changed. cargo target attempt_outcome::typed_stage_history_preserves_cause_and_legacy_readers. Asserts B3's result. Read the persisted stage history with bounded output, stable first cause and exact head. Older rows remain readable and missing history is unknown.

## Non-goals

Extra automatic writer turns, expanding review/routing privileges and broad telemetry schema changes are outside scope.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --bin pg-spawnd native_writer:: && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test attempt_outcome`.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Driver fake emits each stage type and verifies one same-head retry for transient, only change and scope enter a writer turn, and the first cause survives a later error and process restart. | X1 |
| B2 | E2 | An acknowledged or provably completed push is not repeated; a genuine transient with no completed update may retry once if the head remains pinned. | X2 |
| B3 | E3 | Read the persisted stage history with bounded output, stable first cause and exact head. Older rows remain readable and missing history is unknown. | X3 |

## Open questions

- What wait applies when a transient provider reset exceeds the stage deadline? Default: keep the stage deferred with a visible reset and consume the retry when the exact head becomes eligible. Option: close explicitly as infrastructure unavailable and require the authorized existing resume path.
- How should ambiguous old producer diagnostics map during migration? Default: only typed positive transient proof permits a retry; preserve unknown cause and private log when classification cannot be made. Option: add a narrowly reviewed mapping for a documented legacy code.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
