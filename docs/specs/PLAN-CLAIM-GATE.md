# PLAN-CLAIM-GATE

- plan_source. D-7503, slice A of plangraph:PLAN-CLAIM-GATE. Source identity SHA-256 a431e23547dc84d00d63a2a4243d49e3d12564e70d91181906ed65df11302a3e (the six goal points of the slice A brief).
- base commit. f342ab6d8324f9f3bc5d2ea764f50b90df846bb9
- card SHA-256. 5e77bfff284abfd9feb57e5d6dce44fdbd435f504feb4d4612c5d188d298af9d
- tree SHA-256. 1168030696aecc7f4484ae72eb105a31159b23d18861c4c5ee28182f4ebf19f0
- evidence_after_deploy. On the deployed Keeper and hosts, retain the `plangraph spec starts` output of one day and, for one project set to `refuse`, one refused writer claim on an item without a spec.

## Objective

A writer does not start on an item whose spec is not on main without the project knowing it. A project counts such starts or refuses them.

## Decision sources

- D1. D-7503, slice A: one function answers whether a packet is valid, each project has the modes notice and refuse, every writer start asks, and each start without a packet is counted. No own table, migration or new dependency, and no judgement by age or code paths.
- D2. D-7457: an item may be defined and planned without a spec.
- D3. D-7207: Rust only. The Python Store and spawner stay as they are.

## State and ownership

- Keeper owns the answer, the mode and the record. Callers outside a claim carry the refusal.
- A packet is valid when `docs/specs/ID.md`, `ID.card.yaml` and `ID.tree.tsv` are in the tree at the tip of the main reference Keeper has for the project and the card parses as one YAML document. The answer is ok, `needs_spec` with the first missing file or the parse error, or `unknown` when the tip or tree cannot be read.
- The mode is `repos.<project>.spec_gate` of Keeper's config, `notice` or `refuse`, read at start. Absent and every other value mean `notice`; Keeper warns about another value. The gate is installed before Keeper serves a request.
- A record is one `audit_log` row with action `spec_gate`: item key (which names the project), word as code, `path=`, `mode=`, detail, actor and time. A claim records with its committed lease; a refusal records before it is raised. A row says that a start was asked about and judged, not that the start happened: it may exist although the caller gave up.
- Asked: an open item of kind `lane`, or a key Keeper does not know yet. Not asked: a live claim (no new claim is prepared), a resume or fix round (per item key: a key an earlier writer round of the batch carried), a claim through `plangraph spec claim`, every other kind, define and plan.
- The keys asked are the one the start takes (`item_key`, else `item`, else `PLANGRAPH_SPAWN_ITEM`) and the members of a batch, in the recorded form (no repeated project prefix).
- The question comes before the spawner checks the checkout; a start that then fails on it can leave a record.
- It is asked where a launch enters, before placement can forward it. A refused launch is never sent. The card carries the answered keys (`spec_gate_asked`) and the verdict (`spec_gate_notice`), no address and no token.
- Keeper looks at the time between judging and recording, best effort: past 8 seconds of judging it answers `unknown` and records nothing. A caller that gets no answer in its 10 seconds goes on with `unknown`. A start outside a claim that gets no answer from a configured Keeper is `unknown` on stderr and goes on, in every project: the mode is known to Keeper only. Without `PG_URL` there is no Keeper to ask.

## Call paths

- E1. `rust/plangraph-cli/src/keeper_policy/spec_gate.rs::packet` is the one answer, `refuses` the mode and `report` the grouping. The card loader is `rust/plangraph-cli/src/spec/packet.rs::load_card`.
- E2. The claim door: `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate.rs::bind_spec_gate` wraps `_prepare_claim` and `_commit_claim` of `src/plangraph/keeper/store_verbs.py:192` and `:211`, bound in `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs`. Claim, batch claim and phase-worker claim pass it; the feeder and the native batch claim before they launch. A refused member of a batch claim gets its own error row.
- E3. `POST /v1/spec_gate` answers the starts below and takes `claim_for_spec` for `plangraph spec claim KEY` in `rust/plangraph-cli/src/spec/mod.rs`. The caller is `rust/worker-core/src/spec_gate.rs`.
- E4. Native writer: `pg-spawnd lane-admit`, which `src/plangraph/spawner/overflow.py:884` runs, asks in `rust/pg-spawnd/src/lane_admit.rs::admit_native` through `lane_keeper.rs::spec_admit_card` (path `spawner`), for keys the card has no answer for; the notice goes on the card and into the run record.
- E5. MCP `plangraph_agent_spawn`: `rust/pg-spawnd/src/spawn.rs` and `placement.rs::checkout_spawn` call `lane_admit.rs::admit_spec` for a writer that is not native, and `placement.rs::native_spawn` calls `admit_native`, after the request is validated (path `spawner`).
- E6. Typed-batch session: `rust/pg-spawnd/src/session/mod.rs` calls `external_run.rs::ask_spec` right before a new session starts (path `fleet`). A dry run, a resume and a restart are not asked.
- E7. Hand launch: `rust/plangraph-cli/src/writer_launch.rs` and `plan_order_launch.rs` ask before the spawner runs, native or not (path `hand`); E4 asks only what the card has no answer for and a review seat is not asked.
- E8. `plangraph spec starts [--hours N]` reads the records of the caller's projects.

Not asked in this slice: a writer that is not native, for an unclaimed item, started by the Python spawner CLI or the Python MCP server, and a fleet session without a typed batch brief.

## Reuse

The card loader of the spec tools, Keeper's Git adapter and pinned main tip, `audit_log`, the repository entry of `keeper.json`, and the Keeper request of the lane guard, moved to `rust/worker-core/src/spec_gate.rs::request`.

## Dispatch prerequisites

- Held at dispatch false

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::a_packet_needs_all_three_files_on_main_and_a_card_that_parses. Asserts B1's answer for a whole, missing, unparsable and unreadable packet.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::a_project_refuses_only_when_its_setting_says_refuse. Asserts B2's default and the two modes.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_and_starts_ask_for_the_packet_and_leave_one_record. Asserts B3's claim and batch claim in both modes.
- X4. E4, changed. cargo target pg-spawnd::spec_gate_starts::lane_admission_of_a_native_writer_asks_the_gate. Asserts B3's refusal at native lane admission.
- X5. E5, changed. cargo target pg-spawnd::spec_gate_starts::an_mcp_writer_spawn_asks_the_gate_before_route_and_launch. Asserts B3's refusal before route and launch.
- X6. E6, changed. cargo target pg-spawnd::session::lane_tests::a_fleet_writer_batch_asks_the_spec_gate. Asserts B3's refusal of a typed-batch session.
- X7. E7, changed. cargo target plangraph-cli::writer_launch::a_hand_launch_without_a_packet_is_refused_before_the_spawner. Asserts B3's refusal before the spawner runs.
- X8. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_and_starts_ask_for_the_packet_and_leave_one_record. Asserts B4's exempt starts that leave no record.
- X9. E3, changed. cargo target plangraph-cli::writer_launch::spec_starts_and_spec_claim_ask_the_gate. Asserts B4's request of the claim for spec work; that the claim is not refused is X8's scenario.
- X10. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_and_starts_ask_for_the_packet_and_leave_one_record. Asserts B5's one record per start and unknown.
- X11. E8, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::the_report_counts_starts_per_project_and_keeps_unknown_apart. Asserts B5's counts and keys per project and word.
- X12. E8, changed. cargo target plangraph-cli::writer_launch::spec_starts_and_spec_claim_ask_the_gate. Asserts B5's the report request and its 24-hour default.
- X13. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_and_starts_ask_for_the_packet_and_leave_one_record. Asserts B6's define without a spec and no record.

| Check | Test file |
| --- | --- |
| X1 X2 X11 | `rust/plangraph-cli/src/keeper_policy/spec_gate.rs` |
| X3 X8 X10 X13 | `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate/tests.rs` |
| X4 X5 | `rust/pg-spawnd/tests/spec_gate_starts.rs` |
| X6 | `rust/pg-spawnd/src/session/lane_tests.rs` |
| X7 X9 X12 | `rust/plangraph-cli/tests/writer_launch.rs` |

## Non-goals

Not in this slice:

- Slice B: one automatic spec refresh per batch, with the ready members of a feeder or hand batch starting.
- Slice C: freshness of a spec against code changes, with confirmations and the continuation of started work.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The answer is ok, needs_spec with the missing file or the parse error, or unknown when main or its tree cannot be read. Age and code paths are not compared. | X1 |
| B2 | E1 | A project is in notice unless its setting is refuse. | X2 |
| B3 | E2 E4 E5 E6 E7 | Each writer start asks. notice goes on and is recorded. refuse stops the start and names needs_spec, the item key and what is missing. | X3 X4 X5 X6 X7 |
| B4 | E2 E3 | A live claim, a resume or fix round, a claim for spec work and an item that is not a lane are not refused. | X8 X9 |
| B5 | E2 E8 | Each start without a packet leaves a record with project, key, path, mode and time. One command prints numbers and keys per project, unknown apart, 24 hours by default. | X10 X11 X12 |
| B6 | E2 | Defining and planning an item without a spec stays allowed. | X13 |
