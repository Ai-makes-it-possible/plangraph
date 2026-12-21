# WRITERS-NEVER-DIE-ON-A-WAIT

plan_source: Supplied WRITERS-NEVER-DIE-ON-A-WAIT digest, Plan A4 and the four incident records. The referenced standalone design is absent from the pinned main.
base commit: 00bd13543
card SHA-256: d1a5641fbee85e3bd9e9a58e7344fe69444cd4473d26329b9413028268914f06
tree SHA-256: 3fab12e8d570e11832e89f4bc8637585710840d155abe81991b852ad8c607d5f
evidence_after_deploy: Retain ten admission or queue records and ten matching start receipts, the destination checkout and verified head, RAM samples and measured drain time. Record the loaded-host and substituted-head refusals.

## Objective

Admit fixed-folder writer cards once on their pinned head, or retain them in an observable queue until a registered checkout can accept them.

## Decision sources

Use the resolved registered repository and approved exact commit as identity. A proposed destination must explicitly register a checkout for that project and satisfy role, private checkout and RAM policy, including the receiving host's fresh observation. Preserve the exact requested commit during transport. An independently changed branch tip requires re-admission with an authorized new binding. The stale-base incident supplies a separate repair path, and does not permit changing the pinned test or launch head. Preserve the native resume incident spec's saved session identity.

## State and ownership

Keep one durable queue owner and one admission identity per batch/item set and pin. Persist enqueue time, reason, origin and attempt identity before acknowledging. Release a claim after a refusal that could succeed on retry. A time limit raises a visible wait failure with the record retained for recovery. A lost acknowledgment is reconciled to the receiver's authoritative run record before retrying. Existing disk pause/resume and duplicate-run incident specs remain the authorities for their respective paths. This change exercises their contracts where they intersect queued admission.

## Call paths

E1 handles initial native CLI and tool admission via rust/pg-spawnd/src/placement.rs::native_spawn and fixed checkout entry through checkout_spawn. E2 is the forwarded request and the destination launch guard in native_writer_commands.rs. E3 is the same queue ownership flow for retry, resume and restart. Restrict the session placement branch that currently allows a below-floor local fallback for this class. Keep the existing receive-side checkout/head and trust gates active even when origin placement has prechecked them. The two Rust doors currently delegate to the Python compatibility spawn adapter. Move fixed-folder owner selection and queueing into the common Rust door, then call the existing compatibility receiver only after binding a destination and head. The old Python CLI invocation remains frozen until the corresponding caller cutover is authorized.

For each mapping below, use the canonical fragment name from `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. The tree uses the fragment placeholder.

- `rust/pg-spawnd/src/fixed_folder_queue.rs -> docs/operations/spawner-remote-placement.md`

## Reuse

Use rust/worker-core/src/hosts.rs::HostRegistry::resolve for registered host identity and the registered repository resolver for checkout identity. Use package placement ranking and the existing run record and duplicate admission guard. Keep review placement outside this writer-specific queue.

## Tests

| Test | Entry | Case | File | Label | Named test or probe | Expected result |
| --- | --- | --- | --- | --- | --- | --- |
| X1 | E1 E2 E3 | B1 | `rust/pg-spawnd/tests/placement_spawn.rs` | changed | `ten_fixed_folder_cards_drain_once_on_pinned_heads` | Drive ten requests against a preferred host below the RAM floor and one eligible registered target. Inject timestamps and a restart or lost acknowledgment. Assert exact heads, single starts, floor and bound. |
| X2 | E1 E2 | B2 | `rust/pg-spawnd/tests/placement_spawn.rs` | changed | `fixed_folder_admission_refuses_unregistered_checkout_and_head_substitution` | Submit an alias resolving to an unregistered checkout and a forwarded request with a substituted head. Assert neither starts and a registered exact-head control still admits. |

## Non-goals

Preserve review queue behavior, existing remote native resume protocol, protected checkout policy and the separate stale-base repair order.

## Acceptance

Run the card test and repeat the ten-card scenario on the authorized fleet. Check each card's enqueue or admitted receipt, that its only start is on the intended commit, and its destination was measured above the RAM floor at admission. Record the configured drain bound and one visible refusal per invalid fixture.

```sh
sh -ec 'one() { result=$(cargo test --offline --locked --manifest-path rust/Cargo.toml -p "$@") || { printf "%s\n" "$result"; return 1; }; printf "%s\n" "$result"; printf "%s\n" "$result" | grep -Eq "^test result: ok[.] 1 passed; 0 failed; 0 ignored;"; }; one pg-spawnd --test placement_spawn ten_fixed_folder_cards_drain_once_on_pinned_heads; one pg-spawnd --test placement_spawn fixed_folder_admission_refuses_unregistered_checkout_and_head_substitution'
```

## Open questions

- Q1. How should the drain bound be expressed? Options: wall deadline from enqueue or bound measured from the first eligible capacity sample. Default: report both and use a configured bound from the first eligible sample, with a separate alert for prolonged resource unavailability.
- Q2. Are disk pause, auto-rebase and duplicate batch handling prerequisites or changes in this item? Options: consume the corresponding incident fixes as prerequisites or reopen this contract to include those ownership changes. Default: existing incident fixes own their contracts, and this item covers their admission intersections.
- Q3. Which legacy CLI callers may cut over in this lane? Options: activate the Rust door for fixed-folder cards under the existing enrollment gate, or hold legacy activation until the named callers can switch. Default: hold legacy activation until every fixed-folder producer has been inventoried and verified against the Rust door.
