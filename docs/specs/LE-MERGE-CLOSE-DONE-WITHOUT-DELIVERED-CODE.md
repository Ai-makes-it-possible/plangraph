# LE-MERGE-CLOSE-DONE-WITHOUT-DELIVERED-CODE

- plan_source. keeper item plangraph:LE-MERGE-CLOSE-DONE-WITHOUT-DELIVERED-CODE (incident of 2026-11-25). Source digest SHA-256 f3ba6ab81c83a7781e16e057b87c5de51b2741078cea550179313bed88331455 (of the item block in the writer brief).
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. ab6810594b229a94d52fab691ca0c239096ec33eba733ce56802470480efd635
- tree SHA-256. 305c3fb08371aae560e9081d7499c84e3c4bd56e5d96c49ade4e3b4fdec4667d
- evidence_after_deploy. After the keeper restart, run `plangraph merge-close` as a preview and record the keys listed with `delivery_outside_item_paths`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

The automatic merge close does not close an item on a commit that carries its trailer but changes none of the item's own files.

## Decision sources

- Built already: per-item attribution (commit `31f2c1c9f`, `refresh_preview/python/delivery/classify.rs::classify`): a landing delivers an item only through a commit with that item's own `Plan-Item` trailer and a changed path outside `docs/specs/`, `changelog.d/` and `docs-map.d/*.map` (`refresh_preview/claim_landings.rs::Observation::delivery_names`). `LE-KEEPER-MERGED-HINT-TRAILER-ONLY` holds that rule. Missing: a resolution or fix commit with copied trailers and unrelated code still counts.
- D-7207: Rust only. No Python change.
- Decided: the item's paths are the `write_set` of `docs/specs/<bare ID>.card.yaml` at the pinned default tip of the repository that is scanned. The "lane diff" of the item text does not exist in the keeper.
- Decided: an item whose card is confirmed absent (the packet is not complete at the tip) or has no `write_set` entry outside the three record places keeps today's rule. So does a trailer of another repository's item, whose card is not in this tree.
- Decided: a card that could not be read is not a missing card. The close is deferred with `evidence_unverified: landing_diff_unavailable` when the inventory read fails or times out, the card blob is unreadable or the card does not parse; it never falls back to the trailer alone.
- Decided: the close that the router asks for with a GO row (`delivery/manual.rs`) and the plain-merge proof (`delivery/plain.rs`) stay unchanged.

## State and ownership

`classify.rs::Delivery` gets `outside: BTreeSet<String>`: trailer names that had a qualifying commit in this landing but no commit that touches their card paths. A name stays in `code` only when at least one of its commits in the landing changes a path of its `write_set`. The three record places are dropped from the `write_set` before the comparison. A `write_set` entry matches a path when it is equal to it; an entry that ends with `/` or holds `*` or `?` matches by its text before the first of those characters. One `spec::prerequisite_git::Inventory::read(repo, head, deadline)` per `classify` call, cards cached by bare ID. A failed inventory read makes `classify` return no class; an unreadable or unparsable card drops the class of the landing that names it. `delivery_proofs` already refuses a landing without a class.

`claim_landings.rs::Observation` gets one accessor for its `paths`.

## Call paths

- E1. `store_waiver.py::_merged_auto_proofs` -> `delivery.rs::delivery_proofs`, fed by `delivery.rs::warm_delivery_classes` -> `classify.rs::classify` before the writer lock. When no proof is accepted and a warmed class lists the key in `outside`, the refusal is `evidence_unverified: delivery_outside_item_paths`. Order of reasons: `landing_diff_unavailable`, `delivery_outside_item_paths`, `spec_only_landing`. `refresh_preview/report.rs::refusal_gate` returns the new word as its own gate, as it does for `spec_only_landing`.

## Reuse

`Inventory::whole_set_card` for the card, `saphyr` as in `prerequisite_git.rs::card_owner` for `cards.<ID>.write_set`, `names_item` for the two spellings of a key. The test reuses `scope/tests/delivery/harness.rs` and `trailers::git`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::delivery::item_paths::a_trailed_commit_outside_the_card_paths_closes_nothing. Asserts B1's refusal: main holds a card for `demo:PATHS` with `write_set` `src/paths.rs`; a PR lands one commit with `Plan-Item: demo:PATHS` that changes only `tests/other.rs`; preview and apply close nothing and list `evidence_unverified: delivery_outside_item_paths`. Fails on the base: the item closes. The case seeds the whole packet (`.md`, `.tree.tsv`, `.card.yaml`), which `whole_set_card` needs.
- X2. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::delivery::item_paths::a_commit_on_a_card_path_still_closes. Asserts B2's close: the same repository with a second PR that changes `src/paths.rs` closes the item, and an item without a card closes on any code path.
- X3. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::scope::tests::delivery::item_paths::an_unreadable_card_defers_the_close. Asserts B3's defer: with a whole packet whose card does not parse, the commit of X1 closes nothing and lists `evidence_unverified: landing_diff_unavailable`. Fails on the base: the item closes.

Mount `item_paths` from `scope/tests/delivery.rs`. The test identities follow the module path `cargo test -- --list` prints.

## Non-goals

No change of the GO close, of the deploy, seat or proof gates, of trailer rules or of stored data.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A copied trailer on an unrelated change leaves the item open with a refusal line. | X1 |
| B2 | E1 | A change of the item's own files closes it, and items without a card behave as before. | X2 |
| B3 | E1 | A card that cannot be read defers the close. | X3 |

`docs/keeper-operations.md` gets the rule and the new refusal word beside `spec_only_landing`. The card's `check_cmd` passes.
