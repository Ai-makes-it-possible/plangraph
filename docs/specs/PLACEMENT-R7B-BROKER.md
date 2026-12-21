# PLACEMENT-R7B-BROKER

plan_source: Supplied item contract for plangraph:PLACEMENT-R7B-BROKER, batch sb11-1102
base commit: 38e38aaee
card SHA-256: f1db491089f8cd0fd799de697098465270256ecfd6336448d5b03e2055616fef
tree SHA-256: 7ce0a03bb04b7d49ae2d4ea4fa914b2e6e5ecba3375bcd77e2887d0f75afce7d
evidence_after_deploy: The exact serving SHA needs a scoped GO, two independent non-writer families and judge. Attach the receipts for concurrent claim, withdrawal and re-placement from an authorized canary and show caller-scoped read-back for all three credential types.

## Objective

Serve authenticated keeper job operations with one transactionally live attempt per run.

## Decision sources

Rev 6.4 R7B and the receipt adopter mapping in `docs/ext-action-receipts-adopters.md` govern job verbs. Read the authenticated session claim and its epoch, host principal, caller/mode/repo/override policy and structured job record. Scope reads to an authorized session or owning host. The submission capability exists at item claim, before any job. Execution lease is minted at host poll. Finalization authority binds the submission and is usable only by the approved finalizer. Reject credential substitution and log sanitized denial reasons.

Q1. Where should the Rust route run and how is claim issuance wired? Choose between keeper-side Rust broker behind the existing reverse proxy with a broker issuance using the committed current item-claim read-back, or wait for the Rust keeper HTTP/claim boundary. The proposed default is a sidecar backed by a claim-bound issuance transaction if the keeper owner confirms its identity and claim source. The sidecar verifies the committed claim and epoch before it issues the capability. If issuance must be returned inside the item-claim mutation, bind that integration to the Rust claim port before dispatch. Do not add a Python route implementation.
Q2. Where should the broker find the canonical policy and limits? Choose between a versioned keeper-installed table consumed by both broker and daemon, or an existing approved fleet policy projection. The proposed default is keeper-installed policy with explicit body, per-principal rate and poll deadline limits chosen by the owner before rollout.

## State and ownership

The migration-10 tables at `src/plangraph/keeper/schema_pg_spawner.py` own hosts, attempts, blobs and publication. Add the Rust-owned schema step for an authoritative per-run lock record and credential bindings. Anchor the lock before an attempt exists. Each mutating verb locks that run row and then checks attempt identity, status and generation in one transaction. Keep the partial unique live index as the last guard. Submit replay returns the stored attempt for the same run, attempt, caller and payload hash. A changed payload or foreign capability is refused with no allocation. Withdraw succeeds only while queued. Cancel records intent separately. Unknown execution blocks re-placement until resolved by positive evidence. Failed transactions roll back both state and receipt.

## Call paths

E1/E4. Add host probe POST/GET, jobs POST, jobs/poll, per-job status and record POST, conditional withdraw, cancel POST and scoped wait GET. Add a caller-scoped sealed bundle read by run ID and attempt number. Resolve the attempt’s result blob server-side with the same authorization as status. Refuse an unsealed blob or a stale attempt. Return the descriptor on metadata reads and stream the bounded bytes on the bundle read. Scope host updates and poll to the authenticated host and bind all job mutations to the attempt in the path. Validate body and principal before acquiring resources. Keep poll sleep outside a transaction. Recheck capacity and claim in a short transaction on wake. Bind a deployment-scoped service with least-privilege access behind the keeper proxy.
E2/E3. At the authenticated session's item claim, obtain a submission reference from the authoritative claim through the selected integration. Persist issuance in a transaction that verifies the current holder and claim epoch before any job exists. Revalidate the policy at daemon dispatch (client in R7C), with the policy generation the broker used. Transport a disposition digest, retain a retry-readable receipt and preserve failure ambiguity across disconnect.

## Reuse

Retain migration-10 rows and constraints and the action vocabulary in `docs/ext-action-receipts-adopters.md`. Use `rust/pg-receipts/src/lib.rs` for receipt types where its public contract applies and the existing test helper at `rust/test_support/keeper_postgres.rs` for the PostgreSQL fixture. The broker owns the execution claim, renew, status, record, salvage and cancel acknowledgement transitions and the finalization claim, renew, step and takeover transitions. Apply attempt identity and current generation guards inside the same transaction as the write. R7C consumes these endpoints and retains client-side execution and publication evidence.

## Tests

- **E1**, new test in a new file, `rust/pg-spawnd/tests/keeper_broker.rs`, `broker_distinguishes_credentials_and_scopes_reads` drives broker HTTP routes and an actual keeper PostgreSQL fixture, including authorized current-attempt bundle metadata and download, foreign callers and an unsealed or stale attempt.
- **E2**, new test in a new file, `rust/pg-spawnd/tests/keeper_broker.rs`, `submission_replay_requires_same_payload_and_owner` drives claim-issued capability, duplicate POST and network retry.
- **E3**, new test in a new file, `rust/pg-spawnd/tests/keeper_broker.rs`, `poll_withdraw_resolve_and_replace_have_one_live_winner` drives competing connections and rollback injection.
- **E4**, new test in a new file, `rust/pg-spawnd/tests/keeper_broker.rs`, `probe_poll_and_wait_apply_body_rate_and_deadline_limits` drives host endpoints and bounded long polls.

## Non-goals

The scope excludes direct remote spawning, client-side process management and publication takeover. Gate rollout on TEMPORAL-G2-HOLD and the approved broker serving boundary.

## Acceptance

Run `cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test keeper_broker` and the card smoke checks. Verify every listed E-row runs at its named target. Attach green CI and the item's required independent review.

Resolve each docs-map placeholder before writer scope is installed. Derive the canonical filename from the corresponding source pattern using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. New patterns cover `rust/pg-spawnd/src/keeper_broker.rs`, `rust/pg-spawnd/src/keeper_broker.sql`, `deploy/systemd/pg-spawner-broker.service`, `rust/pg-spawnd/tests/keeper_broker.rs`. Map to the affected documentation already listed in the write set.
