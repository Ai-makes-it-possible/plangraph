# LE-PARALLEL-LANDERS-VOID-EACH-OTHERS-GO-UNDER-STRICT-PROTECTION

- plan_source. Keeper item `plangraph:LE-PARALLEL-LANDERS-VOID-EACH-OTHERS-GO-UNDER-STRICT-PROTECTION` (batch p9sg digest). D-7095, D-7109, D-7110, D-7113, D-7115 and D-7116 record the old race. D-7266 and D-7267 govern queue landing and delta review.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 81fbd331b7f9eeed67e0d142284749731e8680067024ec9c0b4ea0c138daabdb
- tree SHA-256. b33b28ba4683b6cb6de711e93f6ad2f6b3fb62f47635b2e9cd35112a5b6b7650
- evidence_after_deploy. Capture two independently authorized PRs in queue order. Show the original reviewed heads, the green merge-group results, the landed merge SHAs, and the corresponding post-merge Keeper evidence.

## Objective

Admit independently reviewed PR heads to the protected GitHub merge queue without invalidating their authorization when main advances.

## Decision sources

D-7266 and D-7267 supersede serial manual landers and pre-merge GO as the normal plangraph main admission path. AGENTS.md and the attended operating model assign queue admission to the attended session. Rule 3.124 (D-7133 and D-7149) already retired per-PR router GO on the legacy train path. The forge now owns moving-base integration and the `merge_group` checks in `.github/workflows/tests.yml`. A queue candidate may change as main moves while the independently reviewed PR head remains constant. Review remains tied to the PR head and evidence scope under protected tier policy. The forge still requires its current checks and admission rules.

The admission input is a pinned repository, PR number and full PR head, using the existing protected review policy to collect the covered parts and current votes. Read the forge's open, non-draft, main-target PR identity and merge queue status. A stale expected PR head or a newly invalid review scope gives a refusal. A changed base by itself leaves the head authorization valid. Pending required checks return a wait. Conflicts and red queue results return the PR to its own branch for the existing fix and delta review flow.

## State and ownership

The attended session uses its configured forge identity. Give the queue a compare-and-enqueue request on the PR node and expected head. Validate the returned queue entry against that head. Forge queue state is authoritative. In shadow mode read and report the complete eligibility answer without queuing. On retry, first read by repository, PR and head, and return an already queued or merged disposition only if the identity binds. If the response is lost and readback cannot prove the result, return an unknown disposition for reconciliation. Never update the PR branch by code in response to a base move.

## Call paths

- E1. Add `plangraph land-train queue-admit --repo DIR --pr N --head SHA [--apply]` to `land/cli.rs`. Use the existing forge adapter and protected review evidence. Default to read-only. In apply mode send the expected-head-conditioned queue mutation under the same caller context. Treat a forge refusal as authoritative and expose its reason. Assert a newer PR head receives no queue authorization from an older receipt.
- E2. The attended operating model uses E1 for admission. Reuse the exact merged-commit binding from LAND-SETTLE-WIRED-INTO-MERGE-LAND. After that contract is present, extend the readback at land/finish.rs::read_landed to accept verified green merge-group evidence when the PR head lacks a matching full run. Bind repository, PR, original head, queue candidate SHA, actual comparison base and landed tree through forge provenance. The existing previous-main argument must agree with the actual landing base. Require the protected workflow and latest successful attempt for that candidate. Refuse an unbound CI run and preserve the legacy exact-head check for direct historical records. Publish Keeper close evidence after confirmed arrival on main. Leave merge-group state policy to the required workflow gate, including the separate LAND-FREEZE-ON-RED-MAIN specification. Preserve merge-group checks and keep the old exact-head GO contract for legacy callers of `go_land.rs::run_request`.

## Reuse

Use the protected review families and tier logic shared by go_verify.rs, and the forge adapter behind main_gh.rs. Read merge-group attempt jobs through land/prior_ci.rs::attempt_jobs. Preserve `finish.rs::read_landed` as the post-merge identity boundary. The merge queue replaces the old pre-merge direct merge for this path.

## Tests

- `queue_admission_keeps_two_reviewed_heads_landable_across_base_advance` drives the CLI adapter with a fake forge. The first PR lands before the second is queued, then the queue prepares a new merge group for the second. Assert the latter is queued with its original reviewed head, without a direct merge, branch update or pre-merge GO.
- `queue_admission_refuses_head_changes_and_reconciles_lost_replies` drives shadow, apply and retry through a fake transport. Assert draft, red, conflict and moved-head results, verify no mutation in shadow, and prove a lost reply followed by a matching queue read does not duplicate admission. Also prove finish accepts a green bound merge-group run without full CI on the PR head, and refuses an unrelated green queue candidate.

## Non-goals

Legacy train reconstruction, branch-protection changes and reissuing an old GO for a changed PR head are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p plangraph-cli --lib queue_admission
```
