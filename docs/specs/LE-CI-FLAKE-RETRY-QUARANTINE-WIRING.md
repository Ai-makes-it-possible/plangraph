# LE-CI-FLAKE-RETRY-QUARANTINE-WIRING

- plan_source. Keeper item `plangraph:LE-CI-FLAKE-RETRY-QUARANTINE-WIRING`, supplied spa-1090 item digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `ffc98277726251aa9562285307a970429c7d1ffc41f562500aac755dcea592af`.
- tree SHA-256. `4394ef3bf52beae510e35c863a04c3ef94dfbf25884c2ea7734cf9882a7fce29`.
- evidence_after_deploy. Capture a non-main diagnostic run whose original suite and required gate remain red, whose bound retry identifies the fail-pass test, and whose authorized CI watcher delivers one priority-10 Keeper lesson. Record both Windows reports and replay/deduplication.

## Objective

Produce verified same-checkout flake lessons from CI retries and report quarantine status while preserving the original blocking test result.

## Decision sources

- D-6742 keeps a red result red. D-6751 covers historical workflow scope and preserves required outcomes. Verify current Gate-Edit authority before enabling any replacement workflow. D-7052 records the incidents and urgency, not grounds for skipping a test. D-7266/D-7267 put new work through the native queue, so a reproduced candidate failure remains a failing queue check.
- The digest names retired retry actions and a retired producer. Those paths are absent on this base. The Rust watcher already understands the historical artifact and performs Keeper delivery through `rust/plangraph-cli/src/ci_watch/mod.rs:252–258` and `ci_watch/keeper.rs::define_flake`. Restore producer-side wiring in Rust. Use the actual `git rev-parse HEAD` of the checked-out test source immediately before both executions and keep GitHub's PR head solely as optional attribution. Bind the report to repository ID, run, attempt, unique failed job, suite/partition and runner. For PRs where the forge head is the contributor commit, corroborate the tested merge commit by the pinned workflow's checkout step from the exact job log and the stable event head and base association. Verify that Git object has the expected parents while available. If either proof is missing, retain red and suppress lesson delivery. A queue or push test whose forge head is its tested commit must match it directly (`.github/workflows/tests.yml:90–94`, `ci_watch/flake_artifact/mod.rs::bundle_evidence` and `::classify`).
- Python cases use the full pytest node ID. Rust cases use package ID, target/binary ID and exact test case together throughout selection, logs, classification and lesson key derivation. Resolve Rust identity from structured nextest data or explicit package/target invocations with exact filters where cargo is used. Never guess a target from a libtest case alone. Publish a single retry of the verified failing entries in the same checkout, target/archive, runner and test environment. Require all initial failed entries in a bundle to have corroborated pass outcomes in the retry for a fail-pass bundle, matching the base watcher contract. A mixed fail-pass/fail-fail result preserves both observations for the report and yields no lesson for that bundle. Empty selection, duplicates, retries with identity mismatch or unavailable logs yield no lesson (`ci_watch/flake_artifact/producer.rs::verify`).
- Use one UTC instant for advisory status in both languages. Read exact test ID, owner and start/expiry from the policy checkout's checked-in ledgers. Expiry is exclusive. Keep the existing pytest fallback outside CI. On covered blocking CI commands, pass an explicit empty temporary ledger through the existing `PYTEST_QUARANTINE_FILE` interface and fixed time to avoid the default non-strict xfail path, then read the reviewed ledger for advisory reporting. On Rust blocking commands use the ordinary full selection. Advisory status cannot change either result, and each Windows package must publish its own outcome even if the other fails (`tests/conftest.py:449–464`, `tests/_split_ci_environment.py::quarantine_items`, `.github/workflows/tests.yml:1413–1417` and `:1446–1476`).

## State and ownership

The workflow job owns a private temporary attempt directory and writes the first exit, two execution records, item IDs and advisory report. Preserve the first nonzero exit across upload/report failures and use unconditional post-failure upload unless canceled. Use a versioned report under the existing bounded archive layout. Add exact job labels and canonical artifact names for the current Linux shards, standalone worker partitions and separate Windows jobs. Keep legacy names/IDs for legacy observations and validate the revised records against both logs. The CI watcher owns artifact revalidation, stable deduplication key and Keeper delivery. Keep priority 10 and the existing authorization, budget and durable replay state. An incomplete or untrusted archive never authorizes mutation. Only the watcher can submit to Keeper (`ci_watch/flake_artifact/mod.rs::observe`, `::deliver`, `ci_watch/keeper.rs::define_flake`).

## Call paths

Wrap the selected general and Postgres pytest commands and the existing Linux archive and native-writer legs, standalone worker and independent Windows package commands in `plangraph ci retry-diagnostic`; feed each original test command's result back to the same job. Use the suite's existing runner command as the retry backend. Windows reporting steps run independently with the workflow's post-failure condition. Emit summaries with confirmed, repeated, missing and expired observations and aggregate the two Windows statuses at the report level. Keep `ci-gate` consuming the original required job statuses (`.github/workflows/tests.yml:560–608`, `:949–980`, `:1315–1373`, `:1413–1476`, `:1570` and `:1708–1712`).

In `rust/plangraph-cli/src/ci_watch/scan.rs:132–150`, the watcher lists only main and open PR head SHAs and drops runs with no PR or main target. Add one bounded recent completed-failure query for the active Tests workflow's `merge_group` event. Check exact repository and current attempt and send its artifacts through the same `flake_artifact::observe` and delivery budget. An unattributed queue candidate can produce a verified suite lesson with the queue checkout as evidence. Leave per-PR red task routing and reruns on the existing target-bound path.

## Reuse

Use the existing exact-selection runner surfaces, workspace archive and test adapter. Extend `flake_artifact::producer::verify` to read the revised format and keep the existing consumer job/attempt/archive checks. The watcher derives lesson IDs, verifies producer claims against logs and delivers with its existing client. Keep pytest hooks unchanged under D-7207.

## Tests

- `same_checkout_fail_pass_delivers_one_flake_and_ci_stays_red` drives the producer, uploads through a synthetic artifact and failed job, and runs the watcher with a recording Keeper backend. Give the merge-group run its own SHA outside all open PR heads. Assert priority 10, one definition across replay, unchanged blocking failure and no unrelated PR fix. Then substitute a red retry, missing artifacts and altered checkout.
- `rust_retry_separates_same_named_targets` feeds two package/target IDs with the same case name and distinct outcomes, checks both exact selections and retained per-test observations, then verifies that the mixed bundle files no item. Give each a passing retry as a control and require distinguishable lesson keys.
- `checkout_and_attribution_are_independently_verified` uses a real two-parent PR merge, checks both recorded SHAs, rejects the reversed fields, wrong parents, wrong job or attempt and absent independently observed checkout. A verified merge-group checkout is the direct-head control.
- `windows_quarantine_reports_both_jobs_and_expiry_does_not_weaken_coverage` checks the two split workflow jobs and reporter with one failing package, both ledger languages, expired rows and a reported failure. The pinned base lacks the producer and Windows reporting wire.

## Non-goals

Quarantine enrollment policy and any change to what constitutes a passing full suite remain separate. No automated test waiver, required-job change or Keeper write from GitHub Actions.

## Acceptance

Run the card command and require all four Rust regressions plus the existing watcher integration. A controlled non-main Actions readback must show that the blocking check remains red and a trusted Keeper lesson is delivered exactly once. Start the workflow edit after the timing-pair change.

Planning estimate. 42,000 routing tokens.
