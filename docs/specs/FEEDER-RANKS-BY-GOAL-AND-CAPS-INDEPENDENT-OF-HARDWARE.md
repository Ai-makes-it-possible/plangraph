# FEEDER-RANKS-BY-GOAL-AND-CAPS-INDEPENDENT-OF-HARDWARE

- plan_source. Supplied item contract in spec batch sb6. SHA-256 of the supplied title 3df6174e224e0401e5693b436e766897230badeb4a5b8b97651eb7ead7181e95
- base commit. 6e886ac6e3b689dd2fef8d0b1709ab09c172f9ad
- card SHA-256. 9666a37b417a25da6688d7720369a3eea9ed97969385ad299b2d4c758a4c806c
- tree SHA-256. c941b30d266794bde0953a4aabc1382eff385a5613622fbc9916fa3519043e53
- evidence_after_deploy. Retain 24 hours of feeder decision rows with configured cap, backlog and family refusals, and category on each started batch.

## Objective

Complete the remaining reviewed feeder rank evidence with category on start rows and a fresh post-claim rival check.

## Decision sources

Reuse the reviewed design at 6d2b6102b from lane/specs-le-aa-p10-a. Its approved scope split (a94581a41) assigns fleet concurrency and token budget to FLEET-WRITER-CAP-AND-TOKEN-BUDGET-AT-THE-KEEPER-CLAIM and the rank producer and comparator to the category umbrella. CATEGORY-RANK-CORE now owns the delegated producer and comparator under that umbrella. This packet rebases the remaining review points on main. Dispatch only after the driver reconciles the legacy lane to this packet so there is a single dispatchable copy.

Main already bounds host cap in feeder/capacity.rs::apply, reads the backlog in feeder/backlog.rs::sample, and aggregates barren families in feeder/attempts.rs::skip_barren. f23e983a7 and 214355c13 are partial landing evidence. Preserve these checks and the spec gate. The reviewed outcome promises category on start rows only. Consume the category already delivered by the category prerequisite and report null for an unclassified seed.

## State and ownership

The ready producer owns category and rank. A start row reports its selected seed's category. Feeder policy and the current backlog and attempted-run readers retain their decision ownership. The live post-claim rival read checks the currently claimed member with tracked scope. Run it separately from the earlier admission snapshot so a newly observed rival releases the candidate through the existing epoch fence.

## Call paths

- E1. Use feeder/workflow.rs::tick to report the start row category after CATEGORY-RANK-CORE supplies the typed ready facts. Keep feeder/runtime.rs::decide and the landed cap, backlog and family admission predicates.
- E2. Drive the live claim and reservation flow through feeder/adapters.rs::rival and the existing feeder transport fixtures. A member with files sees a new snapshot after claim and does not launch over the later rival.

## Reuse

Reuse the reviewed design's start-row reporting and the still-open live rival-read regression. Extend changelog.d/FEEDER-RANKS-BY-GOAL-AND-CAPS-INDEPENDENT-OF-HARDWARE.md with the remaining delta after its existing entry. Record the relationship to the two owner items in the runbook. Reuse the approved category implementation and coordinate changes to feeder/workflow.rs with the plan-wave card.

## Tests

For shared feeder and guide files, re-pin after the preceding writer lands and retain the tighter ceiling. Use in-place changes to the projection, move fixture helpers out of the legacy test parent before adding the child declaration, and replace the existing guide sentence without adding lines.

- X1. E1, changed. cargo target plangraph_cli::feeder::runtime::live_tests::start_category::feeder_start_reports_category_and_keeps_existing_limits. Asserts B1's result. Drive a category-bearing and an unclassified seed and retain host cap, backlog and barren-family controls.
- X2. E2, changed. cargo target feeder_transport::rival_reads_a_fresh_snapshot_after_claim. Asserts B2's result. Use the Rust integration fixture to return a changed claimed-item snapshot after the claim and verify the resulting release and absence of launch.

## Non-goals

Fleet reservations and token allowances belong to FLEET-WRITER-CAP-AND-TOKEN-BUDGET-AT-THE-KEEPER-CLAIM. The category producer and ranking belong to CATEGORY-RANK-CORE. Dispatch this dependent slice after its ready contract lands. This card owns the remaining reviewed reporting and verification.

D-7207 keeps Python frozen. Implement behavior and tests in Rust.

## Acceptance

Run the two exact named tests in the card and the independent legacy-priority heldout check.

| Row | Entry point | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Start rows report the seed category or null. RAM for eight with cap three admits three, excessive backlog refuses, and a family with three barren runs across hosts is skipped. | X1 |
| B2 | E2 | A claim on a member with files is followed by a fresh rival snapshot whose conflicting reservation prevents launch. | X2 |

## Open questions

- Which lane carries the remaining reviewed delta? Default: seal this rebased packet and retire the overlapping rank packet on the older lane before dispatch. Option: update the existing lane to this base and withdraw this copy. Keep the approved scope split in either case.

Defaults are proposals for design approval. Dispatch waits for approval of choices that change scope or authority.
