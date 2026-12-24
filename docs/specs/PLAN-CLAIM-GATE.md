# PLAN-CLAIM-GATE

- plan_source. D-7503, slice A of plangraph:PLAN-CLAIM-GATE, cut to the claim by attended-impl-1150. Source identity SHA-256 a431e23547dc84d00d63a2a4243d49e3d12564e70d91181906ed65df11302a3e (the six goal points of the slice A brief).
- base commit. f342ab6d8324f9f3bc5d2ea764f50b90df846bb9
- card SHA-256. 3b3d5bff62bb6dd07417cc931d24a0e2fe6fd40d98bdab99074b7bc977214aeb
- tree SHA-256. ca5922b409af93d177814cee352df038e44f4c7a8683ed4bcfbf15ea3b0eda04
- evidence_after_deploy. On the deployed Keeper, retain the `plangraph spec starts` output of one day and, for one project set to `refuse`, one refused claim on an item without a spec.

## Objective

Part 1: no claim of an open lane passes for an item whose spec is not on main without the project knowing it. A project counts such claims or refuses them.

## Decision sources

- D1. D-7503, slice A: one function answers whether a packet is valid, each project has the modes notice and refuse, the claim asks, and each claim without a packet is counted. No own table, migration or new dependency, and no judgement by age or code paths.
- D2. D-7457: an item may be defined and planned without a spec.
- D3. D-7207: Rust only. The Python Store stays as it is.
- D4. attended-impl-1150: the gate at the claim lands alone. Asking at a launch left this slice.

## State and ownership

- Keeper owns the answer, the mode and the record.
- A packet is valid when `docs/specs/ID.md`, `ID.card.yaml` and `ID.tree.tsv` are regular files in the tree at the tip of the main reference Keeper has for the project and the card parses as one YAML document. The answer is ok, `needs_spec` with the first missing file or the parse error, or `unknown` when the tip or tree cannot be read.
- The mode is `repos.<project>.spec_gate` of Keeper's config, `notice` or `refuse`, read at start. Absent and every other value mean `notice`; Keeper warns about another value.
- A record is one `audit_log` row with action `spec_gate`: item key (which names the project), word as code, `mode=`, detail, actor and time. A noticed claim is recorded with its committed lease, a refused one before the refusal is raised.
- Asked: a claim of an open item of kind `lane`. Not asked: a live claim, a claim through `plangraph spec claim`, every other kind, define and plan.
- The gate has one deadline, made at its start: ten seconds from then, or the end of the claim's preflight budget when that is earlier. Fetching, pinning main, starting the reader, opening the repository, waiting and accepting the answer each ask it first. Past it nothing more is started and the packet is `unknown`; a reader the system refuses to start is `unknown` too. The time Git may take is counted once the request lock is free, and the reader asks again after opening the repository. A claim past its own budget answers as its own time-out does: the lease is unchanged and no `spec_gate` row is written.

## Call paths

- E1. `rust/plangraph-cli/src/keeper_policy/spec_gate.rs::packet` is the one answer, `refuses` the mode and `report` the grouping. The card loader is `rust/plangraph-cli/src/spec/packet.rs::load_card`, the tree reader `rust/plangraph-cli/src/spec/prerequisite_git.rs::Inventory`.
- E2. The claim door: `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate.rs::bind_spec_gate` wraps `_prepare_claim` and `_commit_claim` of `src/plangraph/keeper/store_verbs.py:192` and `:211`, installed by `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::run_daemon` before Keeper serves. Claim, batch claim and phase-worker claim pass it. A refused member of a batch claim gets its own error row.
- E3. `POST /v1/spec_gate` takes `claim_for_spec` for `plangraph spec claim KEY` and `report_hours` for `plangraph spec starts [--hours N]` in `rust/plangraph-cli/src/spec/mod.rs`. The caller is `rust/worker-core/src/spec_gate.rs`.
- E4. The feeder: `rust/plangraph-cli/src/feeder/adapters/http.rs` reads a claim refused with `needs_spec` or `unknown` as a refusal of that item, and `feeder/workflow.rs::tick` goes on with the next one.
- E5. The hand writers: `rust/plangraph-cli/src/main.rs` loads the env file for `spawn-writer` and `launch writer`, which hand `env.rs::keeper_settings` to the spawner.

## Part 2

- A writer launch does not ask the spec question again.
- It needs a live claim on the item.
- That claim has passed the gate.
- Every launch path that names items checks the claim.
- The check runs at the computer where the request enters.

## Reuse

The card loader and the tree inventory of the spec tools, Keeper's Git adapter and pinned main tip, `audit_log` and the repository entry of `keeper.json`.

## Dispatch prerequisites

- Held at dispatch false

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::a_packet_needs_all_three_files_on_main_and_a_card_that_parses. Asserts B1's answer for a whole, missing, unparsable and unreadable packet, and no read without time.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::a_project_refuses_only_when_its_setting_says_refuse. Asserts B2's default and the two modes.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_ask_for_the_packet_and_leave_one_record. Asserts B3's claim and batch claim in both modes.
- X4. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::daemon::the_daemon_installs_the_gate_before_it_serves. Asserts B3's gate being installed before the first request.
- X5. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_ask_for_the_packet_and_leave_one_record. Asserts B4's live claim and non-lane item that are not refused.
- X6. E3, changed. cargo target plangraph-cli::spec_gate_cli::spec_starts_and_spec_claim_ask_the_gate. Asserts B4's request of the claim for spec work; that the claim is not refused is X3's scenario.
- X7. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::claims_ask_for_the_packet_and_leave_one_record. Asserts B5's one record per claim without a packet, unknown apart.
- X8. E3, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::the_report_counts_starts_per_project_and_keeps_unknown_apart. Asserts B5's counts and keys per project and word.
- X9. E3, changed. cargo target plangraph-cli::spec_gate_cli::spec_starts_and_spec_claim_ask_the_gate. Asserts B5's report request and its 24-hour default.
- X10. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::defining_an_item_without_a_spec_writes_no_record. Asserts B6's define by `create_items` without a spec and no record, on PostgreSQL only.
- X11. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::budget::a_read_that_outlasts_the_claim_budget_ends_at_it_and_writes_nothing. Asserts B7's packet read ending with the claim's budget.
- X12. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::budget::a_slow_fetch_leaves_nothing_more_to_start. Asserts B7's gate starting nothing after a fetch that outlasts it.
- X13. E1, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::past_the_deadline_nothing_starts_and_no_answer_is_taken. Asserts B7's late answer not taken and a refused thread.
- X14. E4, changed. cargo target plangraph-cli::feeder::runtime::tests::a_claim_refused_for_its_spec_leaves_the_next_lane_to_start. Asserts B8's two lanes.
- X15. E5, changed. cargo target plangraph-cli::writer_launch::a_hand_writer_asks_the_keeper_of_the_env_file_about_the_lane. Asserts B9's refusal of a lane held elsewhere.
- X16. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::claim::spec_gate::tests::budget::the_wait_for_a_free_lock_is_not_given_back_to_git. Asserts B7's Git time limit counted after the lock is free.
- X17. E1, changed. cargo target plangraph-cli::keeper_policy::spec_gate::tests::an_open_that_outlasts_the_deadline_leaves_the_commit_and_tree_unread. Asserts B7's commit and tree left unread after a slow open.
- X18. E5, changed. cargo target plangraph-cli::writer_launch::a_hand_writer_with_a_keeper_address_and_no_token_file_starts_nothing. Asserts B9's refusal of an address without a token file.

| Check | Test file |
| --- | --- |
| X1 X2 X8 | `rust/plangraph-cli/src/keeper_policy/spec_gate.rs` |
| X3 X5 X7 X10 | `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate/tests.rs` |
| X4 | `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate/tests/daemon.rs` |
| X11 X12 | `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate/tests/budget.rs` |
| X13 | `rust/plangraph-cli/src/keeper_policy/spec_gate.rs` |
| X14 | `rust/plangraph-cli/src/feeder/runtime/tests.rs` |
| X15 X18 | `rust/plangraph-cli/tests/writer_launch.rs` |
| X16 | `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/claim/spec_gate/tests/budget.rs` |
| X17 | `rust/plangraph-cli/src/keeper_policy/spec_gate.rs` |
| X6 X9 | `rust/plangraph-cli/tests/spec_gate_cli.rs` |

## Non-goals

Not in this slice:

- Part 2: the claim check of the launch paths.
- Slice B: one automatic spec refresh per batch.
- Slice C: freshness of a spec against code changes (`spec_stale`, moved and missing files), a mark in `ready`, confirmations and the continuation of started work.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The answer is ok, needs_spec with the missing file or the parse error, or unknown when main or its tree cannot be read. Age and code paths are not compared. | X1 |
| B2 | E1 | A project is in notice unless its setting is refuse. | X2 |
| B3 | E2 | Each claim of an open lane asks, from the first request the daemon serves. notice goes on and is recorded. refuse stops the claim and names needs_spec, the item key and what is missing. | X3 X4 |
| B4 | E2 E3 | A live claim, a claim for spec work and an item that is not a lane are not refused. | X5 X6 |
| B5 | E2 E3 | Each claim without a packet leaves a record with key, word, mode, actor and time. One command prints numbers and keys per project, unknown apart, 24 hours by default. | X7 X8 X9 |
| B6 | E2 | Defining and planning an item without a spec stays allowed. | X10 |
| B7 | E1 E2 | Past the gate's one deadline nothing more is started and the packet is unreadable; a claim past its own budget answers as its time-out does, with the lease unchanged and no gate row. | X11 X12 X13 X16 X17 |
| B8 | E4 | A claim refused for its spec drops that item, and the feeder starts the next lane. | X14 |
| B9 | E5 | With the Keeper named only in the env file, a hand writer for a lane held on another host is refused, and an address without a token file starts nothing. | X15 X18 |
