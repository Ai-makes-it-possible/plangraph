# MUSE-EMBER-REQUIRED-REVIEW-SEAT-OPENCODE-GO-FIRST

plan_source: Supplied keeper digest, D-7190 and D-7192, and the newer ordinary-pair rule from PIPELINE-REVIEW-SLOT-BOOTSTRAP at the pinned base (9fdbb1dba, D-7216 bridge).
base commit: 24894d0b703f28880f85df0e8e0f944a12cf1bdf
card SHA-256: 395e4bb97e46ca3351b4d2655f46e11863e842c43d491aa4c56aa896c88ff17b
tree SHA-256: a1acbdcb9119c0ee29be3d15351de51accceea1134f3737c3bfa43d09c4b8484
evidence_after_deploy: Record Go-first, Meta-fallback and no-Muse route scenarios on the deployed policy. Verify a smart route and an applicable exact-head GO proof through their own gates.

## Objective

Prefer the eligible Muse Ember Go seat and its Meta fallback in review routing while enforcing the deployed seat policy at each review entry point.

## Decision sources

- D-7190 defines the two provider legs and the max effort. `src/plangraph/planner/legs.py:229–237,254–269` and `configuration/opencode/providers.json:12,16–19` already declare them. Keep the Go ID first when admitted, the Meta ID second, and Muse ahead of DeepSeek Flash. Use the existing named Meta admission skip at `src/plangraph/routing_support/liveness.py:43` when the Meta prerequisite is missing. Availability uses current discovery and quota. The digest's dated free offer is historical.
- D-7192's fixed Muse and SubQ pair with substitutes applies at the legacy batch GO proof and the specialized fallback governed by it (`rust/plangraph-cli/src/router_batch.rs:40,176–185`, `rust/pg-spawnd/src/seat_fallback.rs:18`). The newer ordinary-pair contract in PIPELINE-REVIEW-SLOT-BOOTSTRAP takes the first two distinct admitted non-writer families and may choose two outside families where Muse is unavailable or excluded. Preserve that rule (`src/plangraph/planner/seats.py::required_review_pair`, `rust/plangraph-cli/src/routing_policy.rs::selected_seats`). In a smart path, retain the chosen smart seat and include one eligible Muse leg when distinct from the writer and the chosen seat. The older universal hard requirement cannot override current ordinary admission. Scope the family exclusion per writer part, using canonical family identity for Meta and Muse.

## State and ownership

Selection is read-only. The existing group allocator owns bookings and spares. The supervisor retains a healthy smart seat when a Muse leg is refused and can try the admitted sibling in the same family slot under existing retry authority. The report shows a named limited, unserved, credential or same-family reason when a candidate is excluded. A failure leaves the existing retry and approval rules in force. Dry run creates no booking or approval.

## Call paths

Keep the ordinary CLI and API review pair on the Rust policy bridge. Ensure Go and then Meta precede DeepSeek among admitted Muse choices. Port only the existing `if smart_first` block at `seats.py:58–72` to `routing-policy muse-review` in one replacement line. The call is conditional on `smart_first` and returns immediately when Rust returns a selection. A null result falls through to the unchanged weak branch at lines 74–79. `pick_seats`, `uncovered` and weak coverage stay in Python. Rust receives the already-admitted list as ordered `{id,family}` rows, canonical writer-family inputs, and the existing smart preferences and approved weak slot IDs. Credential, quota and other eligibility facts are represented by which candidates survived in `ordered`; the existing route admission computes the associated skip reasons. Rust does not reread credentials or infer absent legs. It canonicalizes families through the existing keeper resolver, preserves the admitted smart primary, and adds at most one distinct Muse candidate, Go then Meta. If there is no routable smart primary, preserve the existing complete weak-pair fallback in that smart branch. Return null or `{order:[index],seats:[index],coverage:[{leg,covers}],open_parts:[],reason:string}` and map indices onto the caller's original `Leg` objects. Keep ordinary and weak seat-count policy in force. Use `seat_fallback.rs` for the existing queue recovery path and keep its overlap/ownership constraints. In the legacy GO verifier keep exact-head evidence, both distinct non-writer seats and the current slot/alias checks. Cover the cases where Meta or DeepSeek serves its designated slot.

## Reuse

Use `selected_seats`, the existing canonical keeper family map, required slot mapping, credentials gate and review receipt checker. Preserve the registry's existing IDs instead of adding a duplicate leg or a max-suffixed model.

## Tests

- `muse_review_command_uses_admitted_indices_and_canonical_families` runs `CARGO_BIN_EXE_plangraph routing-policy muse-review` with a fixture ordered list that places Meta before Go, makes smart distinct, and exposes writer aliases. Require Go with both admitted, Meta when Go is omitted, no duplicate after alias canonicalization, and null when selection cannot be made. This entry point is absent at the base.
- `smart_route_uses_muse_review_bridge_once` drives the actual `pick_native_review_seats` call via the normal route fixture and a Rust command recorder. Require exactly one command invocation for a smart route and none for the weak branch, exact candidate index/coverage round-trip and failure on a malformed native reply. The base invokes no `muse-review` command.
- `review_route_muse_go_precedes_meta_and_flash` preserves ordinary review behavior and drives it with both serves, Go limited, Meta credential absent, both absent, same-family writer and an excluded Muse family. Assert at most one Muse seat, eligible preferred provider, exact skip reasons and the two-outside-family result permitted by the newer rule.
- `smart_review_keeps_primary_and_adds_one_eligible_muse` drives the real selection bridge and checks smart plus Go, smart plus Meta, smart with a canonical Muse writer and the smart absence path.
- `legacy_go_requires_muse_proof_only_under_its_slot_policy` is a preservation check that drives the existing verifier on exact-head fixtures, a Meta substitute, stale/wrong-head proof and a family collision. Preserve the ordinary review proof contract.
- Extend the native queue fallback fixture to show a Go refusal can use Meta under the same allowed slot with no duplicate reservation and never count a mismatched proof.

## Non-goals

Re-enabling fixed slots for ordinary reviews, changing required reviewer counts, or provisioning Meta credentials.

## Acceptance

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test routing_policy && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --lib router_batch && cargo test --locked --manifest-path rust/Cargo.toml -p pg-spawnd --test review_route_policy
```

Coordinate ownership of the routing-policy dispatcher and review-route fixture with the other routing items before staffing.
