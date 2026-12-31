# ONE-PIPELINE-H1-WHOLE-ROSTER-PICK

- plan_source. Keeper item `plangraph:ONE-PIPELINE-H1-WHOLE-ROSTER-PICK`, under `plangraph:ONE-PIPELINE-H1-FEEDER-PICK-IS-HANDED-OVER`; the coordinator's Option 2 for the singleton restriction of the sealed pick.
- base commit. 9c86b66b5a049b35a43e069f004ae6d220f68319
- card SHA-256. 3b986cd6fd3b2509281db0424d6e16aaad3198632f27c3081997ab9420a63cfe
- tree SHA-256. 299ee5d623c11d0a3330304095ea21028f5fe8427fc01588092808052402d969
- evidence_after_deploy. A dry tick over a 5-item proposal stores one waiting pick with all 5 items, and `plangraph feed start-pick ID` on a fixture host books it once and the spawned card passes `plangraph batch admit`.

## Objective

A proposal of related items is sealed, booked, started and budgeted whole. Today `picks.rs::first_pick` holds a proposal of several items as `pick_roster_not_single`, because a pick of its seed alone is refused by `batch_admission.rs::check` while the other items are ready.

## Decision sources

The coordinator chose Option 1 (single-item picks with a live-checked `batch_reason`) as the interim and Option 2 (whole roster) before the feeder may run by itself. Batch size bounds are `batch_admission.rs::MIN_ITEMS` and `MAX_ITEMS`; the card from `launch_text.rs::batch_card` already carries every key, the file union and the `batch_reason` for 2 to 4 items.

## State and ownership

`Pick.items` lists the roster in proposal order; `Pick.spec` and `Pick.wish` stay those of the first item, and every other member must still have its spec on main (`picks.rs::spec_for_item`). `Booking` keeps one pin of epoch, revision and definition per roster member, aligned with `Pick.items`, in place of its three single fields. The start budget and the start journal already take the card's `item_keys`.

## Call paths

`picks.rs::observe` -> `first_pick` -> `select` per member -> `Draft::pick`; `pick_command.rs::start` -> `checks::rebuild` (all members) -> `Booking` -> `launch` -> native claim -> `checks::owner_check`, `backoff::pick::check_claim` (all members), `given::publish`.

## Reuse

`launch_text::batch_card`, `batch_admission::admit_size`, `Booking::authorize_at`, the existing refusal strings. No second roster type: `Pick.items` is the roster everywhere.

## Tests

- `feeder_dry_decision/picks.rs::a_five_item_proposal_is_sealed_whole` drives `plangraph feed --once --dry-run`: one waiting pick, five items, no `batch_reason`.
- `hand_start.rs::a_roster_pick_starts_and_passes_batch_admission` drives `start-pick` with the stub spawner and runs `batch admit` on the spawned card.
- `a_roster_whose_member_changed_is_held` changes one member's epoch, and one member's readiness; each start refuses with its reason.
- `booking.rs` tests: pins per member, `authorize_at` with several items, retry advances every member.
- `a_multi_item_proposal_is_held_and_never_sealed_as_one_of_its_items` is replaced by the whole-roster tests above.

## Non-goals

Choosing the proposal (the dry decision stays as is), changing batch size bounds, a second review round, and the claim path of the native admission.

## Acceptance

The tests above pass, `pick_roster_not_single` and the singleton checks in `Booking::authorize_at`, `retry_epoch`, `check_claim`, `item_check` and `start` are gone, and clippy with warnings denied is clean.
