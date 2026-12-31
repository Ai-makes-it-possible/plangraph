# FEEDER-COUNTS-EVERY-RUNNING-WRITER-WITH-ALL-ITS-ITEMS

- plan_source. SHA-256 0af4d41238587bd96b1d076c616d579c59ca5e11f7ac42f49e4e0bd3d3fb2fc7 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. c58f5a6ee6ac9dbd0e1281756a752468ed40c783ef664f712d9bc1a64771ce8b
- tree SHA-256. 283b256f654f8dfed71b25c1186bae8d2b1c2b9652d645642b03731ff713eacf
- evidence_after_deploy. Compare one feeder trial's writer IDs and full member sets to the owner records of every computer.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Count each admitted live writer once with all the items and file scopes held by its admission.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Spawner admissions flow through owner records to the feeder's placement checks.

Takes in. Run generation, work type and the stored item roster.

Gives. One writer and a full conflict scope.

Replaces. Role and card label as the primary identity.

## Decision sources

Source summary. Pipeline-plan-1307 on December 27. Nine inventory findings and the pick digest binding.

Stored admitted work type and canonical `item_keys` determine writer status and scope, even under a review or research role. Use all validated label keys only when the stored list is absent. An invalid stored list makes the source incomplete. Resolve each key in its own project and block every collision against the full project-qualified scope. Unknown scope retains occupancy and refuses unsafe overlap decisions.

## State and ownership

Merge owner and local evidence by run ID and owner generation, keeping the authoritative nonempty list. Refresh old mirror caches once at rollout via a bounded complete owner read. Renew exact claim epochs from authoritative live ownership even when the record lacks a local PID. Keep existing expiry and claim-ownership fences.

## Call paths

- E1. Use `rust/plangraph-cli/src/feeder/adapters.rs::spawner_listing` with the Rust `rust/pg-spawnd/src/records_ps.rs::list` including failed-owner coverage. Fix `feeder/lanes.rs::live_lane_runs`, `feeder/sources.rs::read_runs` and `feeder/claim_heartbeat.rs::held`. Carry full admission through `rust/worker-core/src/run/lifecycle.rs::projection`, `lifecycle_page.rs::page`, `rust/pg-spawnd/src/run_owner_poll.rs::apply`, `session/external_run.rs::register` and `session/storage.rs::publish`.

## Reuse

Coordinate feeder edits with open PR #1809 at the functions named above. Review r1 X10: rejected, the reviewed base has no feeder pick modules or pick dispatch entry. The unmerged pick digest belongs to the pick implementation in PR #1809. Require it to compare the accepted digest with the exact immutable card bytes before target claim or start and test a changed card there. This packet has nine reproducible base regressions. Update the listing fixtures in `tests/feeder_safety_support/mod.rs`, `tests/feeder_safety/records.rs` and `tests/feeder_safety/live_findings.rs` to exercise the Rust listing entry.

## Tests

- X1. E1, changed. cargo target plangraph-cli::feeder_safety::native_listing_keeps_admission_marks. Asserts B1's Rust writer classification and complete admitted key transport through the production listing. Keep the existing unreadable-host and empty-inventory distinctions in the converted fixture.
- X2. E1, changed. cargo target plangraph-cli::feeder_safety::a_hand_lane_label_cannot_replace_stored_keys. Asserts B1's authoritative stored key preservation under incomplete label evidence.
- X3. E1, changed. cargo target plangraph-cli::feeder_safety::remote_writer_inventory_blocks_both_projects. Asserts B1's one remote review-role writer holding two projects with an incomplete label, counted once and blocks every overlapping file including when the first key belongs to another project.
- X4. E1, changed. cargo target pg-worker-core::run::lifecycle::paging::tests::remote_lifecycle_page_projects_full_writer_admission. Asserts B1's all stored item keys on the actual remote owner page.
- X5. E1, changed. cargo target pg-spawnd::session::external_run::tests::review_role_session_with_writer_admission_is_a_writer. Asserts B1's writer classification during external registration despite its role.
- X6. E1, changed. cargo target pg-spawnd::run_owner_client::polling::tests::owner_poll_backfills_a_preupgrade_run_without_an_event. Asserts B1's full admitted keys are immediately backfilled without a new event through the binary test in `rust/pg-spawnd/src/run_owner_poll_tests.rs`.
- X7. E1, changed. cargo target pg-spawnd::session::storage::tests::numbered_session_writes_all_item_keys. Asserts B1's normal numbered session registration persists full keys.
- X8. E1, changed. cargo target plangraph-cli::feeder_safety::legacy_working_lane_recovers_all_valid_card_keys. Asserts B1's compatibility when no explicit keys exist.
- X9. E1, changed. cargo target plangraph-cli::feeder_safety::live_implementation_without_local_pid_renews_its_claim. Asserts B1's matching epochs, live proof and exact renewal without a PID.

## Non-goals

Leave resumable writer handling and the separate live-start review findings with their items. Serves `WISH-PIPELINE-RUNS-BY-ITSELF`. The chain is stored admission, owner projection, feeder inventory, capacity and overlap refusal.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Count each admitted live writer once with all the items and file scopes held by its admission. | X1 X2 X3 X4 X5 X6 X7 X8 X9 |

Run the card check command and collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

Verify the library and binary selections with `-- --list` before running them. The output must contain X5 and X7 under `--lib session::` and X6 under `--bin pg-spawnd run_owner_client::polling::`.

## Open questions

None.
