# FEEDER-ONE-PLANNER-PREPARES-BATCHES-HOSTS-TAKE-THEM

- plan_source. Keeper item `plangraph:FEEDER-ONE-PLANNER-PREPARES-BATCHES-HOSTS-TAKE-THEM`, D-7723, owner 2026-12-23. SHA-256 of its description and done text as `show` printed them: 493336174590424b4e143d8c1f547a968a4c54dcb05d9e5a89be5d696f744a52
- base commit. 5213f13328545d6523f38af44066d5584aac2ca9
- card SHA-256. 8f0596e385cd16d25ba615377e170fdd4ad6ba2b379212c105a073818ccde9d7
- tree SHA-256. c25142054a4d184f37f6c600d553215bdacfc5af93ced5ffc79492877e0f3810
- evidence_after_deploy. Take time and plan reads per hour, 24 hours before and 24 hours after, in `docs/feeder-decision-evidence.md`; no writer run without a claim in that window.

## Objective

One planner beside the database prepares writer batches; computers and hand writers only take the next one, and no writer runs without a claim.

Short names: `feeder/` = `rust/plangraph-cli/src/feeder/`, `keeper/` = `src/plangraph/keeper/` (frozen Python, never edited), `native/` = `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/`, `spawnd/` = `rust/pg-spawnd/src/`.

## What exists and what is new

| Part | On main at base | New |
| --- | --- | --- |
| Rank and relate | `feeder/selection.rs:151` class, `:221` eligible, `:279` pick_batch | one "started" class; the planner calls them |
| Plan reads | every host tick: ready `feeder/runtime.rs:72`, snapshot `feeder/sources.rs:236`, `feeder/adapters.rs:343` parked, `:403` rival (per member), snapshot for the pool sample `feeder/runtime.rs:333` | all five leave the host tick; the planner alone reads ready and snapshot |
| Claim | `keeper/store_verbs.py:192` _prepare_claim, `:211` _commit_claim, one item each; `feeder/workflow.rs:35` claims a batch member by member | a take that commits all members in one transaction through those two functions; the member loop and rival check are deleted |
| Transaction | `keeper/store.py:143` _write, serialized by `keeper/db_pg.py:256` | nothing |
| Native Keeper route | `native/daemon.rs:116` installs `feeder_backoff` without a Python change | route `batch_stock` in the same way |
| Changed input | `native/feeder_backoff/input.rs:93` definition digest, `:117` spec packet digest | both shared with the take |
| Native migration | `rust/plangraph-cli/src/keeper_deployment_schema.rs`, version 30 | version 31 adds one table |
| Card and brief | `feeder/workflow.rs:168` batch_card, `:199` batch_brief | card carries claims, stock id, start number |
| Lease, expiry, renewal | claim lease, `keeper/store_reap.py`, `keeper/store_verbs.py:367` heartbeat_batch | a host command that calls heartbeat_batch |
| Start budget, capacity | `feeder/adapters.rs:364` reserve, `feeder/mod.rs:161` refusals, `feeder/capacity.rs` | unchanged |
| Writer admission | `spawnd/lane_launch.rs:31` check_writer_lanes; `spawnd/lane_keeper.rs:49` admits without a Keeper | a live claim is required |
| Planner, stock | none | `plangraph batch planner`, table `batch_stock` |

## Decision sources

- D1. Order, relatedness and prerequisites come from the Keeper's ready and snapshot rows as today. Write sets come from the spec card at origin main (`feeder/specs.rs`). Claim authority is the Keeper item row (state, epoch, claimed_by, delegate, lease_until). No free prose decides anything.
- D2. The stock is table `batch_stock` in the Keeper's PostgreSQL schema. Reason: the take must lock a batch and claim its items in one transaction, the stock must survive a planner restart, and a file or a second service could do neither. On the SQLite backend the route answers `unavailable`.
- D3. All stock writes go through the Keeper (one writer per schema, `keeper/db_pg.py:567`). The planner opens a database connection only for its lock.
- D4. The claim guard (open pull request, merged work, newer decisions) runs at publish through `_prepare_claim`, outside the request lock. The take does not repeat it, because it does slow Git and forge reads; it commits through `_commit_claim`. A row validated more than `batch_stock_max_age_seconds` (600) ago is not handed out, which bounds how old a guard answer can be.
- D5. "Started items first": class order is open pull request, CI fix, started (epoch above 0 or an existing work lane), rest; then effective priority, age, key as today.
- D6. Disjointness is by files (`feeder/scope.rs` overlaps). The planner removes candidates that overlap held files before `pick_batch`; the family rule of `overlap` is not applied to held work, or one family could hold one batch only. Held files are those of prepared rows (in the planner also the batches just cut), of rows with a live claim, and of claimed items outside the stock (note files and spec write set, the rule of `rival`, moved to `feeder/holds.rs` and shared).
- D7. A batch has 5 to `batch_max_items` items (policy value 6 becomes 20). Fewer only when the rule of `feeder/batch_admission.rs:50` allows it (no related ready item), so a lone urgent item is not starved.
- D8. "Start number": each batch row has `start_no`, raised by every take. Member claims keep their own epochs as the fence, and the per-item start budget is reserved and dispatched after the take as today.

## State and ownership

- D9. Table `batch_stock`, one row per batch, so a batch is never stored in part: id, project, state (`prepared`, `taken`, `closed`, `discarded`), rank, items (key, task, definition digest, spec digest), files, needs (RAM, disk, CPU pressure ceiling, PostgreSQL, families), validated_at, start_no, request (unique), taken_by, host, claims, lease_until, take_ms, reason. The planner owns `prepared`; the take owns the change to `taken`.
- D10. Planner lock: `pg_try_advisory_lock(PLANNER_LOCK, hashtext(schema))` on the planner's own session, a new constant distinct from those of `keeper/db_pg.py`. A second planner prints `planner_locked` and exits 3. A dead session frees the lock; a planner whose lock connection drops exits.
- D11. Publish is fenced: the body carries the lock session's backend pid and the Keeper requires that `pg_locks` shows this pid holding the lock, inside the publish transaction. Only the principal named by the Keeper config key `batch_planner_principal` may publish (read natively as `native/daemon.rs` reads other config keys). That principal has role `worker`, so the claim guard applies its full checks.
- D12. Publish replaces the prepared set of one project in one transaction. It refuses a whole batch, never part of one, when a member fails the guard, appears twice, or the files overlap held files (D6). Refusals are returned per batch; the planner leaves that key out until its definition digest changes.
- D13. Take, one `_write` transaction per candidate row, in rank order, row locked `FOR UPDATE SKIP LOCKED`. A row whose needs exceed the sent free numbers, or too old (D4), is passed over. Before any claim it checks every member: open, unlocked, dependencies done, same epoch and definition digest, same spec digest at main and packet present, files not held. A failed check marks the row `discarded` with reason `changed`, `claimed_elsewhere`, `spec_lost`, `blocked` or `files_held`, commits only that, and the next row is tried. Otherwise `_commit_claim` runs for every member with the taker as principal (lease default as for item claims), each audited as `claim`, and the row becomes `taken`. An unexpected refusal rolls back the whole transaction. Git reads (spec digests, `record_bases`) run before the transaction, outside the request lock.
- D14. Replay: the same `request` value returns the saved reply while its claims live, so a lost reply takes no second batch.
- D15. A lost computer stops renewing, the reaper opens the items, and the next publish returns a `taken` row whose members are all open to `prepared` with the same id and `start_no`, ranked first, after the guard. A row only partly open is `closed` and its open items are cut again as started items. A failed start releases its claims through `release_held` and follows the same path.
- D16. Renewal: `plangraph claim-heartbeat`, the command named by ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER (not on main), reads this host's active run records and calls heartbeat_batch for `card.claims`. If that item lands first, extend its command. It has its own timer, because the feeder unit is dry-run or held off while writers still run.
- D17. Claim gate, in `check_writer_lanes`: a writer start, restart or resume needs at least one item key, and every key in state `claimed` with a live lease, or `in_review` (fix rounds), held or delegated to this host's principal (`whoami`), at the epoch of `card.claims` where given. Admission then writes the verified epochs into `card.claims`, and `claims` joins ADMITTED_FIELDS of `spawnd/session/external_run.rs`. No key: `claim_required`. PG_URL unset or Keeper unreadable: `claim_unavailable`. `lane_override_reason` overrides only lane collisions, never this. There is no list of exempt items or pull requests: this ends the exception for pull requests 1449 and 1539. Work on a finished item's pull request needs a follow-up item (`skills/keeper-item`).

## Call paths

- E1. `plangraph keeper-restart --deployment-state --apply` installs version 31. `deployment/admin.rs` today requires exactly one preceding version and runs one script; it must run only the missing steps (from 29 both, from 30 the table).
- E2. `GET /v1/batch_stock?project=` (rows, counts, event head, ready review count, take times, lock key; no plan content beyond the rows) and `POST /v1/batch_stock` with `op` publish (planner) or take (`l1`, `worker`). Take body: project, request, host, free RAM, free disk, CPU pressure, has PostgreSQL, barren families to skip. Reply: a batch (id, start_no, tasks, files, claims, lease_until) or none with `stock_empty`, `stock_stale` or `no_capacity`.
- E3. `plangraph batch planner --repo PATH --policy PATH [--once]`, unit `pg-batch-planner.service` on coding-vm, database named by `PLANGRAPH_PLANNER_DSN_FILE`. Every 5 s it reads the view and origin main. It plans when prepared rows are fewer than `batch_stock_target` (8), when the event head or main moved, or when the oldest row passes half the age limit, at most once per `planner_min_interval_seconds` (60). A plan is one ready and one snapshot read, `prepare_prerequisites`, `with_spec_write_sets`, the start budget filter, D6, then `pick_batch` in a loop, then one publish. It uses a clean checkout of its own, detached at origin main.
- E4. `plangraph feed --once`: local capacity and refusals as today, then take, reserve, dispatch and spawn while capacity admits. It reads no ready list and no snapshot; `sources::runs` skips member file scope. A dry run reads the view and reports the head row as `would_spawn`; it takes nothing. The `production_dry_only` hold (`feeder/runtime/command.rs:58`) and `feeder.off` stay.
- E5. `plangraph batch take --out DIR [--repo PATH]` for writers started by hand: measures this host, takes, writes `card.json` and `brief.md` for `plangraph spawn-writer`. A named item outside the stock is claimed with the existing claim verb. `plangraph batch admit` skips the short-batch ready read for a card whose `stock_id` row holds the same keys; `check_prerequisites` still runs for each batch start (`src/plangraph/spawner/seat_spawn.py:236`).
- E6. `plangraph claim-heartbeat` with `pg-claim-heartbeat.timer` every 10 minutes on writer hosts (D16).
- E7. `pg-spawnd lane-admit` (`spawnd/lane_admit.rs:87`, reached by CLI, MCP, forwarded and queued launches through `src/plangraph/spawner/overflow.py:884`) and fleet launch (`spawnd/session/external_run.rs:24`, recheck `:122`), both through D17. A launch forwarded to a host with another principal needs the existing delegate verb first (`keeper/store_verbs.py:305`).
- E8. The native batch claim step (`spawnd/native_batch_services.rs:134`) adopts `card.claims` through its existing adoption path and does not call claim-batch again.

## Reuse

- R1. Serves B2, B4. `_commit_claim`, `_prepare_claim`, `record_bases`, the two digests of `feeder_backoff/input.rs`. No second claim function and no SQL that sets an item `claimed`.
- R2. Serves B8. `decode_task`, `eligible`, `pick_batch`, `related`, `with_spec_write_sets`, `prepare_prerequisites`, `backoff::inspect` and `filter`, the PostgreSQL requirement of `filter_postgres`. No second ranking.
- R3. Serves B9, B10. `admit`, `refusals`, `capacity::apply`, `batch_card`, `batch_brief`, `status_path`, `release_held`, `backoff::reserve` and `dispatch`, the run receipts. Placement stays `placement_record`; the route does not place.
- R4. Serves B12. `check_writer_lanes` and `lane_keeper`. PLAN-CLAIM-GATE uses the same seam: whichever lands second extends the first, and if its migration lands first this one takes the next version.

## Parts

One writer, one pull request each, in this order. Every part adds its own docs, docs-map and changelog lines.

| Part | Content | Tests | Note |
| --- | --- | --- | --- |
| 1 | migration, `holds.rs`, route with view and publish | X1 X2 | deploy needs the keeper-restart GO with backup |
| 2 | take | X3 X4 X5 | after 1 |
| 3 | planner, started class, unit | X6 X7 X8 | after 2 |
| 4 | tick takes, hand take, heartbeat | X9 X10 X11 X14 | after 3; install planner first |
| 5 | claim gate, adoption, skill text | X12 X13 | after 4 is on every writer host |

## Tests

All new and failing on base. X1 to X8, X10 and X11 start the real Keeper on a `pg_worker_core::test_postgres::Fixture` (as `rust/plangraph-cli/tests/keeper_merge_refresh/deployment.rs:19`) with real HTTP; with `PLANGRAPH_REQUIRE_TEST_PG=1` missing tools fail the test instead of skipping it.

- X1. E1, changed. cargo target batch_stock::migration_adds_the_stock_table_once. Asserts B1's result: from 30 and from 29, legacy rows kept, rerun is already_installed.
- X2. E2, changed. cargo target batch_stock::publish_is_whole_fenced_and_file_disjoint. Asserts B3's result: a bad member or overlap inserts nothing of that batch; a wrong pid or principal inserts nothing.
- X3. E2, changed. cargo target batch_stock::twenty_takes_from_three_hosts_never_share_an_item. Asserts B2's result: 20 parallel takes by 3 principals over 8 batches give 8 replies with pairwise distinct keys, every member claimed by its taker, 12 `stock_empty`, every take_ms under 1000, and a replayed request returns its batch.
- X4. E2, changed. cargo target batch_stock::take_discards_changed_claimed_or_unspecified_batches. Asserts B4's result: each reason of D13, no member claimed from a discarded row, the next row is returned.
- X5. E2, changed. cargo target batch_stock::lapsed_lease_returns_the_batch_with_the_next_start_number. Asserts B5's result.
- X6. E3, changed. cargo target batch_planner::second_planner_ends_at_once. Asserts B6's result.
- X7. E3, changed. cargo target batch_planner::killed_planner_leaves_no_half_batch. Asserts B7's result: kill the process while its publish waits on a held database lock; each row is complete or absent, a new planner takes the lock and fills the stock.
- X8. E3, changed. cargo target batch_planner::cuts_started_items_first_into_disjoint_batches. Asserts B8's result.
- X9. E4, changed. cargo target feeder_transport::tick_takes_without_reading_the_plan. Asserts B9's result: the fake Keeper sees no ready and no snapshot; a start refused by the budget releases every claim.
- X10. E5, changed. cargo target batch_planner::hand_take_writes_a_card_and_brief. Asserts B10's result.
- X11. E6, changed. cargo target batch_stock::claim_heartbeat_renews_only_live_runs. Asserts B11's result: ended and unreadable runs are not renewed, a stale epoch is reported.
- X12. E7, changed. cargo target lane_admit::keeper::no_writer_starts_without_a_live_claim. Asserts B12's result: no key, open, other principal, lapsed, wrong epoch and unset PG_URL are refused with a lane override too; claimed and in_review pass.
- X13. E8, changed. cargo target native_batch_services_tests::batch_step_adopts_the_launch_claims. Asserts B13's result.
- X14. E4, changed. cargo target feeder_transport::dry_tick_reports_the_head_batch_and_takes_nothing. Asserts B9's result.

Existing tests of claim order and rival yielding lose their subject in part 4: move each assertion to X3, X4 or X8 and name the move in the commit. Existing spawner tests that start a writer get a fake Keeper with a claim. Frozen Python tests that replace `lane_admit` are unaffected; if one runs the real gate and fails, stop and report it.

## Non-goals

No lifting of the dry-only hold or of `feeder.off` (FEEDER-LIVE-ALL-HOSTS). No new claim state, lease length or reaper rule. No second ranking, claim or placement path. No Python line. No change of `batch form`. No priority between hosts beyond the existing placement record.

## Dispatch prerequisites

- Held at dispatch false

## Rollout and the one owner question

Order: migrate and restart the Keeper (part 1), set `batch_planner_principal`, start the planner, upgrade writer hosts, then release part 5. From part 5 on, running writers continue, but a restart or resume with a lapsed claim is refused until the item is claimed again, and a brief without an item key no longer starts. The router removes its own exception rule for the items of pull requests 1449 and 1539 when part 5 is deployed (it is not recorded in this repository).

Q1 (access, asked before the planner is installed; does not hold dispatch): which credentials does the planner get? Option A, default: a new database login with connect right only (enough for the advisory lock) and a new Keeper principal of role `worker`. Option B: reuse the Keeper's database login and an existing writer token; less to set up, far more access than needed.

Measures. Before: today 54 of 171 trial decisions time out and one decision on ws-build used 41 s CPU; a host tick makes at least 2 plan reads (30 ticks an hour, so 60 an hour and host, more with claims). After, expected: none from the host tick, one snapshot per batch start (`batch admit`), at most 120 an hour for the planner. Both rows are counted from Keeper request records; take time from `take_ms`.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The stock table is added once with a backup and legacy rows stay. | X1 |
| B2 | E2 | 3 computers and 20 concurrent takes give no item twice; batch and items are claimed together, each take under 1 second. | X3 |
| B3 | E2 | A publish stores whole, file-disjoint batches from the lock holder only. | X2 |
| B4 | E2 | A changed, elsewhere claimed or unspecified batch is thrown away at the take. | X4 |
| B5 | E2 | A lapsed lease gives the batch back and its next take has the next start number. | X5 |
| B6 | E3 | A second planner ends at once. | X6 |
| B7 | E3 | A planner killed in the middle leaves no half batch. | X7 |
| B8 | E3 | Batches of 5 to 20 related items, started first, disjoint files, stock of 8 refilled. | X8 |
| B9 | E4 | A computer gets work without reading the plan. | X9 X14 |
| B10 | E5 | A hand writer takes the same way. | X10 |
| B11 | E6 | Claims of live writers are renewed and no others. | X11 |
| B12 | E7 | No writer starts without a live claim, with no exception list. | X12 |
| B13 | E8 | A batch run uses the claims it was started with. | X13 |
| B14 | E4 | Take time and plan reads per hour are recorded before and after. | judged: the numbers exist only on the running fleet / both columns hold a 24 hour window / table in docs/feeder-decision-evidence.md |
