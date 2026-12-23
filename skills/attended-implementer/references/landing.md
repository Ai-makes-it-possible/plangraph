# Landing and the keeper

Read before a landing, a close, or a keeper verb.

## Contents

- Pull requests and merge queue
- Historical reviews and audit
- Rollout and rollback
- Keeper
- Commits and gates

## Pull requests and merge queue

- The assigned attended session admits reviewed pull requests to the GitHub merge queue.
  Open each against `main` from its own batch branch. Run pull request checks in parallel
  and require the applicable review coverage and required checks before queueing. Verify
  each review's binding to the exact PR head and keep legacy approvals confined to legacy jobs.
- Reuse stored passes for unchanged reviewed blobs. Re-review the delta from the last
  reviewed head after a substantive fix. For a `.docs-map` conflict, merge main into the
  affected branch and retain the union of mappings from both sides.
- Ask `plangraph landing arm-pr REPO PR --head HEAD` whether a pull request may enter the
  queue; it names every missing input. Add `--apply` to queue exactly that head. No GO row
  is written by hand. See [computed GO binding](../../../docs/keeper-operations.md#computed-go-binding).
- The merge group is the exact candidate: require full-suite evidence on the exact candidate
  before it lands; an affected-only run on the pull request head does not count.
- The queue merges automatically after its required checks pass. Drop a red pull request
  from the queue and give the writer its failing tests. Verify the corrected head before
  requeueing and let independent pull requests proceed.
- After merge, tell routing the main SHA in one line and remove clean idle worktrees owned
  by the completed runs.

## Historical reviews and audit

- Inventory the closed historical set using harness records of actual service. Record
  base, head, planner version and limits. Retain the original patches, criteria, evidence
  and votes and check available reuse before dispatch.
- After L1, T2, L4 and G5 are landed and deployed and the R2, G1, G2, G3, G4, T2 and L1
  checks pass, materialise the current authoritative manifest and run the deployed import
  against its digest. Require the original patch digest or delivered bytes
  and scope, valid hunks, compatible dependencies and criteria, writer exclusions, proven
  serving family and terminal verdict. Leave unproved or regrouped scope uncovered. Keep
  negatives blocking. Fill missing strict votes and seed the normal audit once across
  restarts. Apply the intake exception only to the frozen historical inventory.
- In force when item T2 lands. Continue while an audit is pending. Record a disposition
  for a negative before queue admission. Withdraw the affected pull request from the
  queue until disposition if it is already queued. After landing, open a repair item. Apply
  the stop rule at every stage:
  make a normal path class strict on a confirmed HIGH, missed audit deadline or exhausted
  cumulative quota allowance.

## Rollout and rollback

- Write the rollout as code (a script or command in the repository): per step a precondition, the
  change, a readback that proves it, and a rollback that undoes it. Run it dry first. Another
  model family reviews it before its first use. The rollback is dry-run too.
- A step whose precondition fails stops the run; it is not retried by hand.
- Keeper: read the live schema version and the build's before any restart. A restart on an older
  schema than the code needs is refused; on a schema rise, name `MIGRATION <version>` on the PR/GO and deploy with `plangraph keeper-restart CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE`, never a plain restart.
- The feeder (`feeder.off` and its unit) stays off until the owner switches it on.
- In force when item G6a lands. Verify the central HTTPS gateway, effective settings on
  each host, restart backoff and central drift. Prove a live attempt tag reaches the call
  log and probe direct transports separately before G1. A witness proxy needs an owner
  decision and its own item.
- In force when item G6b lands after G1. Verify per-host proof and rehearse rollback
  before stopping and disabling the workstation gateway. Keep its data.

## Keeper

- Two principals: router role (`close-merged`, `priority`, `go-row`, `release` of others'
  claims) and l1 role (`claim`, `define`, `incident`, `evidence`, `release`, `heartbeat`; a claim
  holds a 2 h lease). `define --file` takes `{"items": [{"project", "id", ...}]}`; a new item
  needs a goal reaching it through `depends_on`; add the gate edge yourself.
- When a brief produces definition JSON, run `pg define --check --file FILE` before
  submission so Keeper reports invalid rows before applying the batch.
  Source: `rust/plangraph-cli/tests/keeper_define_check.rs::define_check_reports_batch_errors_without_creating_items_or_events`.
- Verify closure after rollout with the dry command before authorised apply:
  `plangraph land-train finish --pr N --previous-main SHA --data-repo DIR
  --deploy host=<h>,unit=<u> --note 'rollout done, schema <n>'` with `PG_LAND_KEEPER_ROUTER` and
  `PG_LAND_KEEPER_L1` set to the two keeper CLI wrappers. The dry run prints the GO row (next
  D-id, GO-KEYS from the delivered commits) and the `go-row check` answer. Close once per
  merged pull request after rollout without delaying unrelated work. Add `--apply` to open and
  merge the data PR, write the deploy rows and run one `plangraph merge-close` pass as the system
  keeper principal. See the [close procedure](../../../docs/landing-train.md#close-a-landed-train).
  Check any `Live:` clause on the live host first. `FLAGGED seats_missing` means the reviewer
  families were not witnessed: close, and record the backfill as a lesson.
- Wait for CI with `plangraph wait ci --pr <n>`: it ends with the run, also while `gh` fails
  (the REST runs of the head decide), and a run of failed reads is a named error, not a timeout.
- Report merged-but-not-live items as deploy debt instead of spending turns on them.
- A claim refused as `stale: premise outdated` needs the item edited to cite the newer decisions;
  skip it unless you work on the item.

## Commits and gates

- Trailer `Writer: claude-<model> <session id> (<note>)`; `Hand-Edit: <reason>` only for at most
  50 changed lines; `Gate-Edit:` and `Test-Removal:` need a D-id. One `changelog.d/` fragment per
  change.
- Before a push: `tools/ci_commit_gate.py check --base origin/main --head HEAD`,
  `tools/check_file_size.py` (its line cap: pay added lines by removing lines),
  `tools/split/scrub_check.py --base origin/main --head HEAD .`, `tools/check_changelog_docs.py`.
- Never push main, never force-push, never bypass a hook.
