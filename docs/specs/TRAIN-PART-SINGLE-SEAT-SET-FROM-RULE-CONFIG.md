# Close the single-seat configuration fallback and documentation gaps

plan_source: Supplied item `plangraph:TRAIN-PART-SINGLE-SEAT-SET-FROM-RULE-CONFIG`, sb4 order, 2026-12-21 10:33 UTC.
base commit: 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
card SHA-256: 1f457f44fad0bafaf12360d99a96aba8aff158768df9a7473cafd6760e47434c
tree SHA-256: 733a3dd4a38dc39b8a29f9465f023c5f504158d5dedc8a46148f4d4fafaea83e
evidence_after_deploy: No separate deploy beyond the installed landing binary. On the next authorized build retain the manifest rule per part and the selected rule source.

## Objective

Make train single-seat configuration provenance and fallback observable through the existing review policy and enforce consistency with the spawner guide.

## Decision sources

Main already loads `_train_part_single_seat` from `src/plangraph/planner/route_policy.json:6` or the runtime policy in `rust/plangraph-cli/src/land/accept_policy.rs::SingleSeats::configured`. Rules support exact leg or resolved family, different writer family, required effort and effort decision, and expiry. `rust/plangraph-cli/src/land/train.rs::Manifest` already records the admitting rule per part. The remaining contract calls for a logged fallback and a `docs/SPAWNER.md` consistency check. Current `docs/landing-train.md:61` explicitly refuses a configured missing file or a missing rules entry.

## State and ownership

Resolve the effective policy once for the gate run, record whether it came from a supplied path, bundled rules or the explicitly approved exact-leg override. Capture the reason for bundled default in the build's evidence. Report rule IDs already produced by the manifest, with no parallel rule table and no new mutable state.

## Call paths

Use `AcceptGate::configured` in `rust/plangraph-cli/src/land/accept.rs` for build, queued review retry and promotion. Preserve the rule-sensitive cache key and expiry behavior. Extend the documentation consistency test in `accept_policy.rs` to check the SPAWNER guide's canonical link and the canonical guide's complete entries and conditions.

## Reuse

Reuse `SingleSeats::parse`, `Rule::qualifies`, and `documented_single_seats_match_the_route_policy`. Keep `docs/spawner-reliability.md#train-part-single-seat-rules` as the single human-readable rules listing.

## Tests

- `single_seat_reports_bundled_rule_source_when_runtime_override_is_unset` runs the configured gate, asserts fallback provenance and the admitting rule.
- `single_seat_reports_explicit_missing_or_invalid_policy` exercises the selected error contract and checks malformed policy remains a refusal.
- Extend `documented_single_seats_match_the_route_policy` to reject a wrong SPAWNER link or canonical rule mismatch.
- Preserve `single_seat_configuration_changes_eligibility` and the expiry suite.

| Test file | File change | Test IDs and status |
| --- | --- | --- |
| `rust/plangraph-cli/src/land/accept_tests.rs` | changed | new `single_seat_reports_bundled_rule_source_when_runtime_override_is_unset`, `single_seat_reports_explicit_missing_or_invalid_policy` |
| `rust/plangraph-cli/src/land/accept_policy.rs` | changed | changed `documented_single_seats_match_the_route_policy`<br>retained `single_seat_configuration_changes_eligibility` |

## Non-goals

Do not change which seat counts, widen explicit overrides, or introduce a separate rules store. Installed resolver isolation is owned by `TRAIN-GPT-ALONE-D6804`.

## Acceptance

Run the card's focused tests. Record the rule source, rule ID and exact part head in the next authorized build evidence.

## Open questions

- What counts as missing configuration? The options are an unset runtime override uses and logs bundled policy while an explicitly named missing file refuses, or an explicitly named missing file also falls back. The proposed default is the first option, which preserves the landed fail-closed contract. A missing rule in an existing file remains an error.
