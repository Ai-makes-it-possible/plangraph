# Landing and the keeper

Read before a landing, a close, or a keeper verb.

## Contents

- Train
- Phase-1 repairs
- Historical reviews and audit
- Rollout and rollback
- Keeper
- Commits and gates

## Train

- Only the assigned attended session uses standing train authority after all gates pass.
  Keep separate owner approval for schema changes, keeper restart and the feeder switch.
- Prepare with `plangraph land-train tick --repo DIR --config FILE` only in `shadow` mode,
  or use `plangraph land-train drive --repo DIR --request FILE` with `admission.publish` disabled.
  Run `drive` preparation in an isolated clone so a remerge cannot move a managed train ref.
  Before cutting beta or publishing, check that merged open PR heads are recorded as folded
  parts or the push hook can refuse with `open_pr_merged`.
  Use `plangraph land-train check --repo DIR --base REV --head REV` for the base-pinned train
  check. Set SHA to the still-current managed candidate and run
  `plangraph review --gate --repo DIR --head SHA --base origin/main`. Require exit 0 and
  successful `review-gate` status on that same still-current SHA.
  Cut or publish only through a deployed path that binds the operation to that exact managed
  SHA and enforces both gate results before moving the train ref or publishing. Hold the cut
  if the path cannot enforce that binding. Recheck the gate and status if the candidate changes.
  Run full CI on beta at that SHA. Keep legacy approvals confined to legacy jobs.
- Never merge main into individual parts to keep them current. Merge it once at the train head.
- On red, identify the batch by bisection. Run its last failing tests first until green,
  then the affected selection. Bind and gate the replacement candidate before its full CI.
- After merge, tell routing the main SHA in one line and remove clean idle worktrees owned
  by the completed runs.

## Phase-1 repairs

- In M0, record the repair decision and prove the four hand-seat checks on a dry head
  before activating R1. Check existing proof before repeating M0. Reconcile attended and
  pushed alpha, revert bad batches, enumerate findings, inventory historical seats and
  refresh the keeper map. Publish through hooks or pin a named staging ref if refused.
  Give code fixes to writers. Check the central call-log correlation fields.
- Use a repair PR to main only for a phase-1 key. Check its diff against the item's write
  set and require full-suite evidence on the exact candidate. Require two distinct served
  families outside all writers. Attach each completed run with its harness proof
  of serving model and family, writer exclusion, binding to the exact PR head, and explicit
  PASS. Validate all four checks before merge. Require both passes and dispose of every
  REQUEST_CHANGES. Keep T2 out of repair admission.
- Until the deployed tool proves a split-size PASS from two actually served outside families,
  the attended session launches both seats by hand for every repair. Then switch to the tool.
  Put the ordinary CLI seat grammar from `skills/review/references/seat-output.md` in each
  hand-launch brief, including M0's dry run. End with the full `HEAD:` SHA,
  `TEST-GAMING: no` or `TEST-GAMING: yes`, then `VERDICT: PASS` or
  `VERDICT: REQUEST_CHANGES`, each on its own line. Require G1 for direct seats from the tool.
  Manual seats must meet all four hand checks.
  R1 expiry ends both paths. Follow the alpha catch-up and expiry rules in the operating model.
- Verify the repair guards' conditions by hand until R1g is deployed. Once deployed, R1g
  replaces only the manual guard checks. Use the guards and check their bound verdict and
  full-suite receipt.
- Put G2a alone in the first repair PR, within 12 files and 400 changed lines. Then do G6a
  and land LP's spec and model as their own reviewed repair PR. Require LP acceptance before
  R1g and before dispatching T2, L1, L4, G5 and dependent repair or tranche work. Probe
  direct transports after G6a before G1.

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
  for a negative before cut. Between cut and landing, hold or withdraw the affected train
  until disposition. After landing, open a repair item. Apply the stop rule at every stage:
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
  D-id, GO-KEYS from the train commits) and the `go-row check` answer. Close once per train
  after rollout without delaying unrelated work. Add `--apply` to open and
  merge the data PR, write the deploy rows and run one `plangraph merge-close` pass as the system
  keeper principal. See the [landing train guide](../../../docs/landing-train.md#close-a-landed-train).
  Check any `Live:` clause on the live host first. `FLAGGED seats_missing` means the reviewer
  families were not witnessed: close, and record the backfill as a lesson.
- Wait for CI with `plangraph wait ci --pr <n>`: it ends with the run, also while `gh` fails
  (the REST runs of the head decide), and a run of failed reads is a named error, not a timeout.
- Report merged-but-not-live items as deploy debt instead of spending turns on them.
- A claim refused as `stale: premise outdated` needs the item edited to cite the newer decisions;
  skip it unless you work on the item.

## Commits and gates

- Use the trailer `Writer: claude-<model> <session id> (<note>)` or the
  `Hand-Edit: <reason>` exception from the skill. Supply a D-id for `Gate-Edit:` and
  `Test-Removal:` and one `changelog.d/` fragment per change.
- Before a push: `tools/ci_commit_gate.py check --base origin/main --head HEAD`,
  `tools/check_file_size.py` (its line cap: pay added lines by removing lines),
  `tools/split/scrub_check.py --base origin/main --head HEAD .`, `tools/check_changelog_docs.py`.
- Never push main, never force-push, never bypass a hook.
