# MERGE-CLOSE-RELEASE-ROW-RUST-PORT

- plan_source. keeper item plangraph:MERGE-CLOSE-RELEASE-ROW-RUST-PORT (owner valve D-7358). Source digest SHA-256 5365391b9d01cd419cb33e4c4b57bfdd43894826e05071c95018468cbfd4c139 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. fd16ed4f0a3f27d167b35947f2d1e70ae1a4ebaf002f4e24aaf12ff6dddc2d37
- tree SHA-256. f86c2df7d9e2cdf0c8b7bdd13c00d67df0ff6f3bfefc231f29dfca02e23bade5
- evidence_after_deploy. None; the CI of the pull request is the evidence. No deploy: only tests and docs change.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The tests that pull request #1678 changed in Python exist in Rust, their Python copies are deleted, and a Rust test pins that a close on release receipts records its release row.

## Decision sources

- Standing: the row is built by Rust. `keeper-policy host-sync-proof` returns it or `null` (`rust/plangraph-cli/src/keeper_policy.rs:89`, `Deployment::proof`; test `rust/plangraph-cli/tests/keeper_merge_refresh/read_only.rs:31`). The store records it whenever it was returned (`src/plangraph/keeper/store_waiver.py:690`, `if release:`).
- Standing: the pairs gate is Rust (`keeper_policy/deploy_pending.rs`). Rows dated before and after the landing are covered for one case (`rust/plangraph-cli/tests/keeper_deploy_pending/close.rs`), and part hosts from a train's `Deploy:` lines for rows with no floor (`refresh_preview/daemon/named_tests/deploy_scope.rs`).
- Decided: "Rust decides whether a close records the row" is that reply: a row means record, `null` means do not. No production code changes.
- Decided: the new cases drive the Keeper with PyO3 objects or extend the existing native harness. Add no Python source text, also not inside a Rust string, except a changed value in a script that stands.
- D-7624 is named by the item as newer. It is not readable from the repository; the premise was re-checked against the code at the base commit and holds.

## State and ownership

No state changes. Python changes are deletions only:

- `tests/test_keeper_close_merged_review_fixes.py`: `test_unit_closes_once_every_named_host_reports_active`, `test_one_host_missing_keeps_the_item_open`, and the line `w.clock.t = 1_800_000_000` in `_ships`.
- `tests/test_keeper_deploy_gate_paths.py`: `test_train_deploy_hosts_are_read_from_the_part_that_ships_the_unit`.

`_ships` itself stays for its other callers.

Open point, owner: should `keeper-policy deploy-pending` itself return the row beside the missing pairs, as the item text says? The store reads that reply as a list (`src/plangraph/keeper/store_close.py:497`), so this needs a changed Python line, which the item also forbids. Options: (a) keep the two commands; (b) one changed line under D-7358. Default: (a). The writer builds (a) and does not wait.

## Call paths

- E1. `store_close.py::_deploy_pending` -> `keeper-policy deploy-pending`: the Keeper filters deploy rows by the landing floor before it asks.
- E2. `store_waiver.py::_close_merged_auto` -> `host_sync_deploy_ref` -> `_record_evidence`, driven by the native frozen close in `refresh_preview/scope/tests/release.rs::exercise_legacy_frozen_close`.

## Reuse

The fixture, roster, git history and evidence helper of `deploy_scope.rs`. The store, receipt and assertions of `exercise_legacy_frozen_close`. No new harness.

## Tests

X1, X2, X4 and X5 live in `rust/plangraph-cli/src/keeper_policy/refresh_preview/daemon/named_tests/deploy_scope.rs`. X1 and X2 each give `_landing_floor` an epoch and dates its rows with `at`. A port passes on the base; it is new in Rust.

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::daemon::named_tests::deploy_scope::named_hosts_clear_the_gate_only_with_rows_dated_after_the_landing. Asserts B1's pairs: two named hosts, a service and its timer; rows dated before the floor prove nothing; rows after it on one host leave exactly the other host's two pairs; rows on both leave none.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::daemon::named_tests::deploy_scope::manifest_train_scope_clears_the_real_deploy_gate. Asserts B2's pairs: the pairs name only the hosts of the parts that ship them; the same rows leave all of them when dated before the floor and none when dated after it.
- X3. E2, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::scoped_preview_pages_only_current_eligible_keys_and_reuses_prefetch. Asserts B3's row: a second item without a live clause and with no deploy targets closes on the offered receipt with exactly one verified deploy row equal to it. Before #1678 no row was written.
- X4. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::daemon::named_tests::deploy_scope::a_close_waits_for_every_named_host. Asserts B5's closes, the assertions of the deleted Python tests: over a Store with mocked scans and the real `_deploy_pending`, stubbed as in `scope/tests/release.rs::LEGACY_FROZEN_CLOSE` and built with PyO3 objects as in `scope/tests/delivery/trailers/manual.rs`, with one host missing `close_merged` returns exactly that host's two pairs as `missing`, the automatic pass lists them and the item stays open; with rows on both hosts each path closes it.
- X5. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::daemon::named_tests::deploy_scope::a_train_close_finishes_the_notes_sibling_and_holds_the_shipping_item. Asserts B6's closes, those of the deleted train case: a Git train with a notes-only part (`Deploy: wrong-host`) and a part that adds a unit (`Deploy: alpha, beta`), each item's scan from the native `deploy_snapshot` request as in X2: the automatic close closes the notes item, lists the other with `alpha` and `beta` pairs and none of `wrong-host`, and closes it once both hosts report.

## Non-goals

No change of the gate, of the receipt proof, of any `.py` file under `src/`, or of the other tests in the two Python files. No port of GO rows (KEEPER-GO-READ-PATHS-PORTED-TO-RUST).

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Only rows dated after the landing prove a named host's units. | X1 |
| B2 | E1 | Part hosts decide the pairs, with rows after the landing. | X2 |
| B3 | E2 | A close that rests on release receipts records its release row. | X3 |
| B4 | E1 | The three Python tests and the clock line are gone and no Python line is added. | judged: a diff fact / `git diff --numstat origin/main -- '*.py'` / every line shows 0 added |
| B5 | E1 | The manual and the automatic close keep the item open while a named host is missing and close it afterwards. | X4 |
| B6 | E1 | On a train the notes-only sibling closes and the shipping item waits for the hosts of its own part. | X5 |

`docs/keeper-delivery-evidence.md` says in one sentence that a close on release receipts records its deploy row. The card's `check_cmd` passes.
