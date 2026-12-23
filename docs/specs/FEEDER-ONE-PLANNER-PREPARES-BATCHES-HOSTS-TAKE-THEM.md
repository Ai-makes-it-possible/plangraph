# FEEDER-ONE-PLANNER-PREPARES-BATCHES-HOSTS-TAKE-THEM

- plan_source. Keeper item `plangraph:FEEDER-ONE-PLANNER-PREPARES-BATCHES-HOSTS-TAKE-THEM`, D-7723, owner 2026-12-23. SHA-256 of its description and done text as `show` printed them: 493336174590424b4e143d8c1f547a968a4c54dcb05d9e5a89be5d696f744a52
- base commit. 5213f13328545d6523f38af44066d5584aac2ca9
- card SHA-256. 8fdcf8526d1b5ac10574c23a4427b4d56acf07c997f05de3939c9fd206eb5bd3
- tree SHA-256. 2b9b61b7a30d3e223c7488e2ad98949093046f6c56a869762e6fdd7d3f0b94cf
- evidence_after_deploy. Batch claim time and plan reads per hour, 24 hours before and 24 hours after, in `docs/feeder-decision-evidence.md`; no writer run without a claim in that window.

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
| Native migration | `rust/plangraph-cli/src/keeper_deployment_schema.rs`, version 30 | version 31 adds two tables |
| Card and brief | `feeder/workflow.rs:168` batch_card, `:199` batch_brief | card carries claims, stock id, start number |
| Lease, expiry, renewal | claim lease, `keeper/store_reap.py`, `keeper/store_verbs.py:367` heartbeat_batch | a host command that calls heartbeat_batch |
| Start budget, capacity | `feeder/adapters.rs:364` reserve, `feeder/mod.rs:161` refusals, `feeder/capacity.rs` | unchanged |
| Writer admission | `spawnd/lane_launch.rs:31` check_writer_lanes; `spawnd/lane_keeper.rs:49` admits without a Keeper | a live claim is required |
| Planner, stock | none | `plangraph batch planner`, tables `batch_stock` and `batch_takes` |

## Decision sources

- D1. Order, relatedness and prerequisites come from the Keeper's ready and snapshot rows as today. Write sets come from the spec card at origin main (`feeder/specs.rs`). Claim authority is the Keeper item row (state, epoch, claimed_by, delegate, lease_until). No free prose decides anything.
- D2. The stock is table `batch_stock` in the Keeper's PostgreSQL schema, with table `batch_takes` for take requests (D14). Reason: the take must lock a batch and claim its items in one transaction, the stock must survive a planner restart, and a file or a second service could do neither. On the SQLite backend the route answers `unavailable`.
- D3. All stock writes go through the Keeper (one writer per schema, `keeper/db_pg.py:567`). The planner opens a database connection only for its lock.
- D4. The claim guard (open pull request, merged work, newer decisions) runs at publish through `_prepare_claim`, outside the request lock. The take does not repeat it, because it does slow Git and forge reads; it commits through `_commit_claim`. A row validated more than `batch_stock_max_age_seconds` (600) ago is not handed out, which bounds how old a guard answer can be.
- D5. "Started items first": class order is open pull request, CI fix, started (epoch above 0 or an existing work lane), rest; then effective priority, age, key as today.
- D6. Disjointness is by files (`feeder/scope.rs` overlaps), within one project. The planner removes candidates that overlap held files before `pick_batch`; the family rule of `overlap` is not applied to held work, or one family could hold one batch only. Three file sets exist: T, the rows in `taken` with a live claim; O, claimed items outside T (note files and spec write set, the rule of `rival`, moved to `feeder/holds.rs` and shared); P, the `prepared` rows. Each check compares against these and no others. Planner cut and publish: T, O, the rows publish keeps (those D15 returns) and the other batches of the same publish; never a row this publish retires or replaces. Take: T and O; never the candidate row or another `prepared` row.
- D7. A batch has 5 to `batch_max_items` items (policy value 6 becomes 20). Fewer only when the rule of `feeder/batch_admission.rs:50` allows it (no related ready item), so a lone urgent item is not starved.
- D8. "Start number": each batch row has `start_no`, raised by every take. Member claims keep their own epochs as the fence, and the per-item start budget is reserved and dispatched after the take as today.

## State and ownership

- D9. Table `batch_stock`, one row per batch, so a batch is never stored in part: id, project, state (`prepared`, `taken`, `closed`, `discarded`), rank, items (key, task, definition digest, spec digest), files, needs (RAM, disk, CPU pressure ceiling, PostgreSQL, families), validated_at, start_no, taken_by, host, claims, lease_until, take_ms, reason. The planner owns `prepared`; the take owns the change to `taken`.
- D10. Planner lock: `pg_try_advisory_lock(PLANNER_LOCK, hashtext(schema))` on the planner's own session, a new constant distinct from those of `keeper/db_pg.py`. A second planner prints `planner_locked` and exits 3. A dead session frees the lock; a planner whose lock connection drops exits.
- D11. Publish is fenced: the body carries the lock session's backend pid and the Keeper requires that `pg_locks` shows this pid holding the lock, inside the publish transaction. Only the principal named by the Keeper config key `batch_planner_principal` may publish (read natively as `native/daemon.rs` reads other config keys). That principal has role `worker`, so the claim guard applies its full checks.
- D12. Publish replaces the prepared set of one project in one transaction. It refuses a whole batch, never part of one, when a member fails the guard or the PLAN-CLAIM-GATE evaluator, appears twice, sits in a row publish keeps, or the files overlap (D6). Refusals are returned per batch with their members. The planner holds a refused member back only while the cause lasts: a file or claim holder until that claim is gone, a dependency until it is done, and any other guard answer (merged work, decisions, a forge or work index that could not be read, `keeper/store_context.py:636`) until the definition digest changes or 10 minutes pass.
- D13. Take, one `_write` transaction per candidate row, in rank order, row locked `FOR UPDATE SKIP LOCKED`. A row whose needs exceed the sent free numbers, or too old (D4), is passed over. Before any claim it checks every member: open, unlocked, same epoch and definition digest, same spec digest at main and packet present, not parked and prerequisites resolved by `feeder/selection/prerequisites.rs` over the rows read in the transaction (`Prerequisites::parked`, the authority `feeder/workflow.rs:334` uses), the claim evaluator of PLAN-CLAIM-GATE, files not held (D6). A failed check marks the row `discarded` with reason `changed`, `claimed_elsewhere`, `spec_lost`, `blocked`, `needs_spec`, `spec_stale` or `files_held`, commits only that, and the next row is tried; the two spec reasons also go to that evaluator's refresh-due list. Otherwise `_commit_claim` runs for every member with the taker as principal (lease default as for item claims), each audited as `claim`, and the row becomes `taken`. An unexpected refusal rolls back the whole transaction. Git reads (spec digests, write sets, evaluator inputs, `record_bases`) run before the transaction, outside the request lock; a claimed item first seen inside it passes the row over.
- D14. Replay: a take that claims writes one `batch_takes` record in the same transaction, unique on (project, authenticated taker, `request`): stock id, start_no, claims, reply. The lookup runs inside the take's transaction, so simultaneous duplicates give one take. The record is never rewritten or removed, by D15 or a later take. The same taker's request returns the saved reply while all its claims live at those epochs, else `request_spent`; it never takes again. Another taker's equal value is another request.
- D15. A lost computer stops renewing, the reaper opens the items, and the next publish returns a `taken` row whose members are all open to `prepared` with the same id and `start_no`, ranked first, after the guard. A row only partly open is `closed` and its open items are cut again as started items. A failed start releases its claims through `release_held` and follows the same path. The writer of a cut-off computer is stopped before the reaper can act (D18).
- D16. Renewal: one command, `plangraph claim-heartbeat`, and one timer per writer host, both owned here for local writer claims. It reads this host's run records, renews `card.claims` with heartbeat_batch (at most 200 per call) only for runs proven live as ORCH-CLAIM-HEARTBEAT-LIVE-ROSTER requires (`pg-spawnd claim-writer-live`: running state plus matching process id and start identity, or session proof), so a stale record that still says running renews nothing. Name, proof and limits are that spec's; its command is not on main, so part 4 builds them, or extends the command if it has landed by then. The roster input of that spec and of ORCH-CLAIM-HEARTBEAT-TIMER joins this command and timer, never a second one. An `in_review` claim has no lease and is not renewed. The timer runs apart from the feeder unit, which is dry-run or held off while writers still run.
- D17. Claim gate, one function called from `check_writer_lanes` for writer roles only (implement, fix; not review, judge, research, orchestrate): a writer needs at least one item key, and every key in state `claimed` with a live lease, or `in_review` (fix rounds), held or delegated to this host's principal (`whoami`), at the saved or card epoch where one exists. It runs at every process boundary (E7, E9). Admission then writes the verified epochs into `card.claims`, and `claims` joins ADMITTED_FIELDS of `spawnd/session/external_run.rs`, so a saved record keeps them. A record of a released version with no epochs passes on the live claim alone and saves them. No key: `claim_required`. PG_URL unset or Keeper unreadable: `claim_unavailable`. No renewal pass on this host in the last 20 minutes: `fence_unavailable`. `lane_override_reason` overrides only lane collisions, never this. There is no list of exempt items or pull requests: this ends the exception for pull requests 1449 and 1539. Work on a finished item's pull request needs a follow-up item (`skills/keeper-item`).
- D18. Fence. For each claim of a run not proven ended (an unreadable proof included) the command keeps a deadline on the host's boot clock: the moment the last successful renewal or take was sent, plus lease_until minus the reply's server time, so host clock skew and suspend cannot move it. A run with no stored deadline starts from its card's lease_until, and with none is due. A pass stops a run by a verb `pg-spawnd claim-writer-stop RUN_ID` over the existing `cancel_run` paths (`spawnd/jobs.rs:16`; fleet writers by the existing session stop) when the Keeper says the claim is gone (state open, another holder, a newer epoch), or when it could not be renewed or read and less than `claim_fence_margin_seconds` (1800, three passes) is left. `in_review` at the same epoch and holder is held. A stop counts only when the process group is gone; else it is retried each pass and the command exits non-zero. Keeper calls have a time limit below the timer period. A suspended host runs no writer; the timer's first pass after wake stops the runs whose deadline has passed.

## Call paths

- E1. `plangraph keeper-restart --deployment-state --apply` installs version 31 under its existing GO, verified backup and separate DDL role, grants the runtime role SELECT, INSERT and UPDATE on both new tables, and adds both to the startup check. `deployment/admin.rs` today requires exactly one preceding version and runs one script; it must run only the missing steps (from 29 both, from 30 the tables).
- E2. `GET /v1/batch_stock?project=` (rows, counts, event head, ready review count, take times, lock key; no plan content beyond the rows) and `POST /v1/batch_stock` with `op` publish (planner) or take (`l1`, `worker`). `project` is required, and both methods apply the visibility rule of `native/feeder_backoff.rs:232` before any read or write: router role or a project of the principal, else `forbidden`. Take body: project, request, host, free RAM, free disk, CPU pressure, has PostgreSQL, barren families to skip, `preview`. Reply: a batch (id, start_no, tasks, files, claims, lease_until) or none with `stock_empty`, `stock_stale` or `no_capacity`. With `preview` the same selection and checks run and nothing is written: no claim, mark or take record.
- E3. `plangraph batch planner --repo PATH --policy PATH [--once]`, unit `pg-batch-planner.service` on the Keeper's own host, database named by `PLANGRAPH_PLANNER_DSN_FILE`. Every 5 s it reads the view and origin main. It plans when prepared rows are fewer than `batch_stock_target` (8), when the event head or main moved, or when the oldest row passes half the age limit, at most once per `planner_min_interval_seconds` (60). A plan is one ready and one snapshot read, `prepare_prerequisites`, `with_spec_write_sets`, the start budget filter, D6, then `pick_batch` in a loop, then one publish. It uses a clean checkout of its own, detached at origin main.
- E4. `plangraph feed --once`: local capacity and refusals as today, then take, reserve, dispatch and spawn while capacity admits. It reads no ready list and no snapshot; `sources::runs` skips member file scope. A dry run sends the same take with `preview` and reports the batch a live tick would get as `would_spawn`, or its refusal. The `production_dry_only` hold (`feeder/runtime/command.rs:58`) and `feeder.off` stay.
- E5. `plangraph batch take --out DIR [--repo PATH]` for writers started by hand: measures this host, takes, writes `card.json` and `brief.md` for `plangraph spawn-writer` into a temporary directory beside DIR and renames it to DIR, which must not exist, so a packet is complete or absent. A failed write releases every taken epoch through `release_held` and exits non-zero; a release the Keeper does not answer is reported with the batch id and claims, which then lapse unrenewed. A named item outside the stock is claimed with the existing claim verb. `plangraph batch admit` skips the short-batch ready read for a card whose `stock_id` row holds the same keys; `check_prerequisites` still runs for each batch start (`src/plangraph/spawner/seat_spawn.py:236`).
- E6. `plangraph claim-heartbeat` with `pg-claim-heartbeat.timer` (`Persistent=true`) every 10 minutes on writer hosts (D16, D18).
- E7. `pg-spawnd lane-admit` (`spawnd/lane_admit.rs:87`, reached by CLI, MCP, forwarded and queued launches through `src/plangraph/spawner/overflow.py:884`) and fleet launch (`spawnd/session/external_run.rs:24`, recheck `:122`), both through D17. A launch forwarded to a host with another principal needs the existing delegate verb first (`keeper/store_verbs.py:305`).
- E8. Native adoption. `spawnd/native_batch_steps.rs:204` reads only a top-level `batch_claims`, while `src/plangraph/spawner/overflow.py:991` sends the admitted card nested under `card`; with no top-level value the grants are taken from `card.claims`, in item order. `spawnd/native_batch_services.rs:134` adopts them and does not call claim-batch again. Its verify step (`:247`) renews `claimed` grants with heartbeat-batch and checks `in_review` grants with `show` (state, epoch, holder or delegate), because heartbeat_batch refuses `in_review` (`keeper/store_verbs.py:385`).
- E9. Restarts and resumes, which skip admission today: fleet respawn and saved restart (`spawnd/session/mod.rs:371`), untyped or unchecked launch input (`spawnd/session/external_run.rs:37`, `:131`; keys by `lane_guard::launch_keys`), native `writer-resume`, `resume` and `resume-local` (`spawnd/native_writer_commands.rs:239`, `:541`). Each calls the D17 gate with the saved keys and epochs before the process starts.

## Reuse

- R1. Serves B2, B4. `_commit_claim`, `_prepare_claim`, `record_bases`, the two digests of `feeder_backoff/input.rs`. No second claim function and no SQL that sets an item `claimed`.
- R2. Serves B8. `decode_task`, `eligible`, `pick_batch`, `related`, `with_spec_write_sets`, `prepare_prerequisites`, `backoff::inspect` and `filter`, the PostgreSQL requirement of `filter_postgres`. No second ranking.
- R3. Serves B9, B10. `admit`, `refusals`, `capacity::apply`, `batch_card`, `batch_brief`, `status_path`, `release_held`, `backoff::reserve` and `dispatch`, the run receipts. Placement stays `placement_record`; the route does not place.
- R4. Serves B12. `check_writer_lanes` and `lane_keeper`. PLAN-CLAIM-GATE owns the one evaluator for claim, first start and the refresh-due list; this item calls it from take and publish (D13) and adds none. First start and resume get its verdict through its own launch gate on the same seam. Its migration, if any, comes first and this one takes the next version.

## Parts

One writer, one pull request each, in this order. Every part adds its own docs, docs-map and changelog lines. In the checks `t` is `PLANGRAPH_REQUIRE_TEST_PG=1 cargo test --locked --manifest-path rust/Cargo.toml`.

| Part | Content | Check | Note |
| --- | --- | --- | --- |
| 1 | migration, `holds.rs`, route with view and publish (X1 X2) | `test -n "$PLANGRAPH_TEST_PG_DSN"`; `t -p plangraph-cli --test batch_stock --test keeper_merge_refresh`; `t -p plangraph-cli --lib feeder::`; `t -p plangraph-cli --test 'feeder*'` | deploy needs the keeper-restart GO with backup |
| 2 | take (X3 X4 X5 X15) | `t -p plangraph-cli --test batch_stock`; `t -p plangraph-cli --lib feeder_backoff` | after 1; calls the PLAN-CLAIM-GATE evaluator |
| 3 | planner, started class, unit (X6 X7 X8) | `t -p plangraph-cli --test batch_stock --test batch_planner`; `t -p plangraph-cli --lib feeder::` | after 2 |
| 4 | tick takes, hand take, heartbeat, fence (X9 X10 X11 X14 X16) | `cargo build --locked --manifest-path rust/Cargo.toml -p pg-spawnd`; the checks of part 3; `t -p plangraph-cli --test 'feeder*'` | after 3; install planner first |
| 5 | claim gate, restarts, adoption, skill text (X12 X13 X17 X18) | `t -p pg-spawnd --test lane_admit --test native_writer --test native_writer_mcp`; `t -p pg-spawnd batch_services`; `t -p pg-spawnd batch_steps`; `t -p pg-spawnd lane_` | after 4 is on every writer host |

## Tests

All new or extended and failing on base. X2 to X8, X10, X11 and X14 to X16 start the real Keeper on a `pg_worker_core::test_postgres::Fixture` (as `rust/plangraph-cli/tests/keeper_merge_refresh/deployment.rs:19`) with real HTTP; with `PLANGRAPH_REQUIRE_TEST_PG=1` missing tools fail the test instead of skipping it.

- X1. E1, changed. cargo target keeper_merge_refresh::deployment::native::migration::deployment_migration_apply_uses_real_psycopg_connection_info. Asserts B1's result: from 30 and from 29 with a separate runtime role and a verified backup, legacy rows kept, then the runtime role inserts, reads and updates both new tables; a rerun is already_installed. It needs `PLANGRAPH_TEST_PG_DSN` and skips without it, so the part check requires it.
- X2. E2, changed. cargo target batch_stock::publish_is_whole_fenced_and_file_disjoint. Asserts B3's result: a bad member or overlap inserts nothing of that batch; a replacement over the files of the replaced set is accepted; a wrong pid or principal inserts nothing; GET and POST for a project outside the principal's scope are `forbidden`.
- X3. E2, changed. cargo target batch_stock::twenty_takes_from_three_hosts_never_share_an_item. Asserts B2's result: 20 parallel takes by 3 principals over 8 batches give 8 replies with pairwise distinct keys, every member claimed by its taker, 12 `stock_empty`, every take_ms under 1000; two simultaneous takes with one request give one batch.
- X4. E2, changed. cargo target batch_stock::take_discards_changed_claimed_or_unspecified_batches. Asserts B4's result: each reason of D13, among them a member parked or given an unresolved input after publish and a stale spec verdict; no member claimed from a discarded row, the next row is returned; a `preview` over a head row that is too old, too large or of a skipped family reports the row the next take gets and writes nothing.
- X5. E2, changed. cargo target batch_stock::lapsed_lease_returns_the_batch_with_the_next_start_number. Asserts B5's result, and that the first taker's delayed retry after the retake is `request_spent` and claims nothing.
- X6. E3, changed. cargo target batch_planner::second_planner_ends_at_once. Asserts B6's result.
- X7. E3, changed. cargo target batch_planner::killed_planner_leaves_no_half_batch. Asserts B7's result: a fixture trigger holds the publish on its second inserted row over an existing set; while it waits a reader sees the old set only; kill the planner, release; the prepared set is entirely old or entirely new, and a new planner takes the lock and fills the stock.
- X8. E3, changed. cargo target batch_planner::cuts_started_items_first_into_disjoint_batches. Asserts B8's result.
- X9. E4, changed. cargo target feeder_transport::tick_takes_without_reading_the_plan. Asserts B9's result: the fake Keeper sees no ready and no snapshot; a start refused by the budget releases every claim.
- X10. E5, changed. cargo target batch_planner::hand_take_writes_a_card_and_brief. Asserts B10's result: DIR holds both files; when the second write fails DIR is absent and every member is open again.
- X11. E6, changed. cargo target batch_stock::claim_heartbeat_renews_only_live_runs. Asserts B11's result: ended and unreadable runs and a record that says running with a gone or reused process id are not renewed, a stale epoch is reported.
- X12. E7, changed. cargo target lane_admit::keeper::no_writer_starts_without_a_live_claim. Asserts B12's result: no key, open, other principal, lapsed, wrong epoch, unset PG_URL and a stale renewal pass are refused with a lane override too; claimed and in_review pass.
- X13. E8, changed. cargo target native_writer_host::batch_services::tests::batch_step_adopts_the_launch_claims. Asserts B13's result: native batch steps run from a saved request shaped as `overflow.py:991` builds it, claims only under `card`, reach execution with zero claim-batch calls.
- X14. E4, changed. cargo target batch_planner::dry_tick_reports_the_first_eligible_batch_and_takes_nothing. Asserts B9's result: with an ineligible head row and an eligible next row, a dry `feed --once` reports the next one; no claim, mark or take record is written.
- X15. E2, changed. cargo target batch_stock::failed_member_claim_rolls_back_the_whole_take. Asserts B2's result: a fixture trigger fails the second member's claim after the first member's write; the row stays `prepared`, both items stay open at their old epochs, and no claim event, audit row or take record exists.
- X16. E6, changed. cargo target batch_stock::cut_off_writer_is_stopped_before_its_lease_ends. Asserts B15's result: with a short lease and margin and the Keeper unreachable to one host, its writer process group is gone before lease_until; only then does the reaper open the items and a second host take them, so one writer runs.
- X17. E9, changed. cargo target native_writer::resume_without_the_live_claim_is_refused. Asserts B16's result: `writer-resume`, `resume`, `resume-local`, fleet respawn and saved restart, each through its real caller, refuse no claim and a stale epoch, and start with the live one.
- X18. E8, changed. cargo target native_writer_host::batch_services::tests::fix_round_of_an_in_review_item_reaches_execution. Asserts B13's result: an `in_review` grant passes admission and adoption with no heartbeat-batch call and the writer runs.

Existing tests of claim order and rival yielding lose their subject in part 4: move each assertion to X3, X4 or X8 and name the move in the commit. Existing spawner tests that start a writer get a fake Keeper with a claim. Frozen Python tests that replace `lane_admit` are unaffected; if one runs the real gate and fails, stop and report it.

## Non-goals

No lifting of the dry-only hold or of `feeder.off` (FEEDER-LIVE-ALL-HOSTS). No new claim state, lease length or reaper rule. No second ranking, claim or placement path. No Python line. No change of `batch form`. No priority between hosts beyond the existing placement record.

## Dispatch prerequisites

- Held at dispatch false
- Item plangraph:PLAN-CLAIM-GATE

## Rollout and the one owner question

Order: migrate and restart the Keeper (part 1), set `batch_planner_principal`, start the planner, upgrade writer hosts, then release part 5. From part 5 on, running writers continue, but a restart or resume with a lapsed claim is refused until the item is claimed again, and a brief without an item key no longer starts. The router removes its own exception rule for the items of pull requests 1449 and 1539 when part 5 is deployed (it is not recorded in this repository).

Q1 (access, asked before the planner is installed; does not hold dispatch): which credentials does the planner get? Option A, default: a new database login with connect right only (enough for the advisory lock) and a new Keeper principal of role `worker`. Option B: reuse the Keeper's database login and an existing writer token; less to set up, far more access than needed.

Measures. Source for both windows: the Keeper's `request_timing` lines (`keeper/timing.py:374`; the daemon logs them) for writer-host principals. Batch claim time: before, the sum of `total_ms` of one batch's claim requests (a writer host's consecutive claim lines of one tick, by journal time); after, `take_ms`, the take request's server time to commit. Plan reads per hour: lines with verb `ready` or `snapshot`, dry and live ticks counted apart. The operator who rolls out part 4 saves the 24 hours before it is installed. The after window is 24 hours after an authorized live rollout (FEEDER-LIVE-ALL-HOSTS); while ticks are dry only, B14 stays open. Today 54 of 171 trial decisions time out, one decision on one worker host used 41 s CPU, and a tick makes at least 2 plan reads. Expected after: none from the host tick, one snapshot per batch start (`batch admit`), at most 120 an hour for the planner.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The stock table is added once with a backup and legacy rows stay. | X1 |
| B2 | E2 | 3 computers and 20 concurrent takes give no item twice; batch and items are claimed together or not at all, each take under 1 second. | X3 X15 |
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
| B13 | E8 | A batch run uses the claims it was started with, a fix round of an `in_review` item too. | X13 X18 |
| B14 | E4 | Batch claim time and plan reads per hour are recorded before and after. | judged: the numbers exist only on the running fleet / both columns hold a 24 hour window / table in docs/feeder-decision-evidence.md |
| B15 | E6 | The writer of a computer cut off from the Keeper is stopped before its items can be taken again. | X16 |
| B16 | E9 | No writer restarts or resumes without its live claim. | X17 |
