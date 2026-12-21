# LE-PARALLEL-LANDERS-VOID-EACH-OTHERS-GO-UNDER-STRICT-PROTECTION

- plan_source. Keeper item `plangraph:LE-PARALLEL-LANDERS-VOID-EACH-OTHERS-GO-UNDER-STRICT-PROTECTION` (batch p9sg digest). D-7095, D-7109, D-7110, D-7113, D-7115 and D-7116 record the old race. D-7266 and D-7267 govern queue landing and delta review.
- base commit. e75569ca387213a86155c6c1a8727b4f225d4b9a
- card SHA-256. 6cdc221012e084f4f2215d29fe74aa335f4aeaa670e03d3478c0d9e733542eb1
- tree SHA-256. 114460c20f7a24de2f140072c6d7938bbde4e1d3863e109f68986d914848728a
- evidence_after_deploy. Capture two independently authorized PRs in queue order. Show the original reviewed heads, the green merge-group results, the landed merge SHAs, and the corresponding post-merge Keeper evidence.

## Objective

Admit independently reviewed PR heads to the protected GitHub merge queue without invalidating their authorization when main advances.

## Decision sources

D-7266 and D-7267 supersede serial manual landers and pre-merge GO as the normal plangraph main admission path. AGENTS.md and the attended operating model assign queue admission to the attended session. Rule 3.124 (D-7133 and D-7149) already retired per-PR router GO on the legacy train path. The forge now owns moving-base integration and the `merge_group` checks in `.github/workflows/tests.yml`. A queue candidate may change as main moves while the independently reviewed PR head remains constant. Review remains tied to the PR head and evidence scope under protected tier policy. The forge still requires its current checks and admission rules.

Admission takes a pinned repository, PR number and full PR head, `--parts FILE` and the launcher's `--accept-dir DIR`. The trusted parts file binds `repo`, `pr`, `head` and `parts` (`land/train.rs::PartIn`). For an ordinary batch use one part at the PR head. For a combined batch use the verified train manifest and its integration head, require exact correspondence with the manifest's parts, and require separate evidence for changed integration scope. Use `land/accept.rs::AcceptGate::configured` and `::require` to read current, exact-head launcher answers. Require the protected-base tier and delta votes for each covered part. A stale, missing or ambiguous receipt, missing coverage or writer-only receipt gives a refusal. Read the forge's open, non-draft, main-target PR identity and merge queue status. A stale expected PR head or a newly invalid review scope gives a refusal. A changed base by itself leaves the head authorization valid. Pending required checks return a wait. Conflicts and red queue results return the PR to its own branch for the existing fix and delta review flow.

## State and ownership

The attended session uses its configured forge identity. Give the queue a compare-and-enqueue request on the PR node and expected head. Validate the returned queue entry against that head. Forge queue state is authoritative. In shadow mode read and report the complete eligibility answer without queuing. On retry, first read by repository, PR and head, and return an already queued or merged disposition only if the identity binds. If the response is lost and readback cannot prove the result, return an unknown disposition for reconciliation. Never update the PR branch by code in response to a base move.

## Call paths

- E1. Add `plangraph land-train queue-admit --repo DIR --pr N --head SHA --parts FILE --accept-dir DIR [--apply]` to `land/cli.rs`. Default to read-only. Extend `ci_watch/github.rs::Github` with typed `enqueue_pull_request(node_id, expected_head)`, with an unsupported default. Resolve PR identity and REST `node_id` through `Github::value`. `Gh` invokes `gh api graphql` with bounded execution, using enqueue variables `pullRequestId` and `expectedHeadOid`. Read back queue entry ID and its bound PR repository, number and head. `queue_admission::admit(&mut impl Github, ...)` is the fake-forge seam. See [GitHub's EnqueuePullRequestInput](https://docs.github.com/en/graphql/reference/pulls#enqueuepullrequestinput). Treat a forge refusal as authoritative and expose its reason. Assert a newer PR head receives no queue authorization from an older receipt.
- E2. The attended operating model uses E1 for admission. Implementation prerequisite edge. LAND-SETTLE-WIRED-INTO-MERGE-LAND at PR 1505 head `1b31fb6236b5` pins the implementation in `land/finish.rs::read_landed` and `land/finish_resume.rs`. Require that implementation on the writer's base, with the forge merge proven on main and close replay keyed to both PR head and exact merge. Then extend the readback at land/finish.rs::read_landed to accept verified green merge-group evidence when the PR head lacks a matching full run. Bind repository, PR, original head, queue candidate SHA, actual comparison base and landed tree through forge provenance. The existing previous-main argument must agree with the actual landing base. While the PR is still queued, resolve its `mergeQueueEntry` through the same `Github` adapter and persist the entry's PR node ID, `headCommit.oid`, `baseCommit.oid`, PR head and repository in a private receipt keyed by repository, PR and original head. Refresh that receipt as queue candidates change. `finish` must match a recorded candidate to the authoritative `merge_group` workflow run for that SHA, successful latest attempt from the protected workflow, and the exact landed tree and comparison base. If the candidate link was never observed or proved, use the existing exact-head finish check or refuse close rather than guessing from a queue branch name. Refuse an unbound CI run and preserve the legacy exact-head check for direct historical records. Publish Keeper close evidence after confirmed arrival on main. Leave merge-group state policy to the required workflow gate, including the separate LAND-FREEZE-ON-RED-MAIN specification. Preserve merge-group checks and keep the old exact-head GO contract for legacy callers of `go_land.rs::run_request`.

## Reuse

Use the protected review families and tier logic shared by go_verify.rs, and the forge adapter behind main_gh.rs. Read merge-group attempt jobs through land/prior_ci.rs::attempt_jobs. Preserve `finish.rs::read_landed` as the post-merge identity boundary. The merge queue replaces the old pre-merge direct merge for this path.

## Tests

- `queue_admission_keeps_two_reviewed_heads_landable_across_base_advance` drives the CLI adapter with a fake `Github` and fixture part receipts in the acceptance directory. Assert enqueue receives the PR node ID and original expected head. The first PR lands before the second is queued, then the queue prepares a new merge group for the second. Assert the latter is queued with its original reviewed head, without a direct merge, branch update or pre-merge GO.
- `queue_admission_refuses_head_changes_and_reconciles_lost_replies` drives shadow, apply and retry through a fake transport. Assert draft, red, conflict and moved-head results, verify no mutation in shadow, and prove a lost reply followed by a matching queue read does not duplicate admission. Also prove finish accepts a green bound merge-group run without full CI on the PR head, and refuses an unrelated green queue candidate.

## Non-goals

Legacy train reconstruction, branch-protection changes and reissuing an old GO for a changed PR head are outside this item.

## Acceptance

Run from the checkout root.

```sh
cargo test --manifest-path rust/Cargo.toml --locked -p plangraph-cli --lib queue_admission
```
