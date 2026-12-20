# MUSE-EMBER-REQUIRED-REVIEW-SEAT-OPENCODE-GO-FIRST

plan_source: Supplied keeper digest, D-7190 and D-7192, and the newer ordinary-pair rule from PIPELINE-REVIEW-SLOT-BOOTSTRAP at the pinned base (9fdbb1dba, D-7216 bridge).
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 71fc1f37dbe14680d888222a5ef26ba11db0f06a62347cea7de0e86d035e9e35
tree SHA-256: 10c76f748902f369e4525d3e41256b75557e0b7ccd890e577be5490187b6af64
evidence_after_deploy: Record Go-first, Meta-fallback and no-Muse route scenarios on the deployed policy. Verify a smart route and an applicable exact-head GO proof through their own gates.

## Objective

Prefer the eligible Muse Ember Go seat and its Meta fallback in review routing while enforcing the deployed seat policy at each review entry point.

## Decision sources

- D-7190 defines the two provider legs and the max effort. `src/plangraph/planner/legs.py:229–237,254–269` and `configuration/opencode/providers.json:12,16–19` already declare them. Keep the Go ID first when admitted, the Meta ID second, and Muse ahead of DeepSeek Flash. Use the existing named Meta admission skip at `src/plangraph/routing_support/liveness.py:43` when the Meta prerequisite is missing. Availability uses current discovery and quota. The digest's dated free offer is historical.
- D-7192's fixed Muse and SubQ pair with substitutes applies at the legacy batch GO proof and the specialized fallback governed by it (`rust/plangraph-cli/src/router_batch.rs:40,176–185`, `rust/pg-spawnd/src/seat_fallback.rs:18`). The newer ordinary-pair contract in PIPELINE-REVIEW-SLOT-BOOTSTRAP takes the first two distinct admitted non-writer families and may choose two outside families where Muse is unavailable or excluded. Preserve that rule (`src/plangraph/planner/seats.py::required_review_pair`, `rust/plangraph-cli/src/routing_policy.rs::selected_seats`). In a smart path, retain the chosen smart seat and include one eligible Muse leg when distinct from the writer and the chosen seat. The older universal hard requirement cannot override current ordinary admission. Scope the family exclusion per writer part, using canonical family identity for Meta and Muse.

## State and ownership

Selection is read-only. The existing group allocator owns bookings and spares. The supervisor retains a healthy smart seat when a Muse leg is refused and can try the admitted sibling in the same family slot under existing retry authority. The report shows a named limited, unserved, credential or same-family reason when a candidate is excluded. A failure leaves the existing retry and approval rules in force. Dry run creates no booking or approval.

## Call paths

Keep the ordinary CLI and API review pair on the Rust policy bridge. Ensure Go and then Meta precede DeepSeek among admitted Muse choices. In `seats.py::pick_native_review_seats` port the smart and legacy-pair selection to Rust with one call line returning ordered indices, coverage and the existing reason. A smart result carries the smart primary and zero or one admitted Muse leg. Canonical same-family rules apply to both. Preserve weak-path distinct family coverage. Use `seat_fallback.rs` for the existing queue recovery path and keep its overlap/ownership constraints. In the legacy GO verifier keep exact-head evidence, both distinct non-writer seats and the current slot/alias checks. Cover the cases where Meta or DeepSeek serves its designated slot.

## Reuse

Use `selected_seats`, the existing canonical keeper family map, required slot mapping, credentials gate and review receipt checker. Preserve the registry's existing IDs instead of adding a duplicate leg or a max-suffixed model.

## Tests

- `review_route_muse_go_precedes_meta_and_flash` drives ordinary review with both serves, Go limited, Meta credential absent, both absent, same-family writer and an excluded Muse family. Assert at most one Muse seat, eligible preferred provider, exact skip reasons and the two-outside-family result permitted by the newer rule.
- `smart_review_keeps_primary_and_adds_one_eligible_muse` drives the real selection bridge and checks smart plus Go, smart plus Meta, smart with a canonical Muse writer and the smart absence path.
- `legacy_go_requires_muse_proof_only_under_its_slot_policy` drives the existing verifier on exact-head fixtures, a Meta substitute, stale/wrong-head proof and a family collision. Preserve the ordinary review proof contract.
- Extend the native queue fallback fixture to show a Go refusal can use Meta under the same allowed slot with no duplicate reservation and never count a mismatched proof.

## Non-goals

Re-enabling fixed slots for ordinary reviews, changing required reviewer counts, or provisioning Meta credentials.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib router_batch && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy
```

Coordinate ownership of the routing-policy dispatcher and review-route fixture with the other routing items before staffing.
