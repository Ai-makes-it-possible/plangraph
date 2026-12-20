# FAST-CHECK-STABLE-SLOT-DEPLOYED-MEASUREMENT

plan_source: supplied keeper digest and existing stable slot reuse fixture
base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a
card SHA-256: eae9b798ce5c86752ed7513ff64da76a0d24284149a8b185fc55e16149cd94e3
tree SHA-256: 891bf623d60edde4f8143c1471310c9374a3da737613c8c8f37f1263ea04dab2
evidence_after_deploy: Attach paired fleet runs, raw counters and comparison from the baseline and deployment windows.

## Objective

Measure the end-to-end wall time and bytes written for comparable deployed fast-check runs with and without stable slot checkout reuse.

## Decision sources

The controlled fixture proves selective recompilation using matching trees and a changed control in `rust/plangraph-cli/tests/fast_check_slot_reuse.rs:95` and records wall time and process write-byte deltas at lines 179–204. Its positive result supplies the hypothesis. Apply `skills/evidence-acquisition/SKILL.md` for windows, artifacts and certainty.

## State and ownership

The evidence collector reads existing run receipts and samples an isolated run process tree. Retain run identity, exact tested tree, code revision, host class, toolchain, selected checks, cache warmness, status, queue time, wall seconds and monotonic write-byte counter deltas. Reject joined rows with missing identity or a reset counter. Preserve failed and excluded runs with their reasons.

## Call paths

Before sampling, record UTC window boundaries and freeze comparable inputs. Use ten matched baseline/deployment pairs at minimum, replaying the same workload per pair with matching test selection, host class, warmup procedure, and cache settings. Baseline runs use the deployed pre-reuse mode or retained equivalent measurements. If the historical store lacks comparable retained counters, run an authorized baseline arm against the pre-reuse revision and label it as a replay. Record queue time and failures to expose a change in host load or workload. Use isolated process-tree accounting for both arms and explicitly identify the counter. Record raw outputs and the exact commands or queries in the evidence attachment. Report counts and median paired differences for wall seconds and bytes written, together with the actual windows, missing data, and uncertainty.

## Reuse

Follow the paired comparison and wall/counter accounting in `rust/plangraph-cli/tests/fast_check_slot_reuse.rs::sample`. Reuse the normal accepted fast-check dispatch and receipts. Keep fixture-only output separate from fleet evidence.

## Tests

Run the existing Rust slot test where its documented prerequisites are available. The measurement acceptance fails with fewer than 20 included runs, mismatched pairs, missing counters or undocumented windows.

## Non-goals

Cache configuration changes or claiming an improvement before the measurements exist.

## Acceptance

Attach the 20 or more comparable runs, paired calculation, exclusions, source locators and window definitions to the keeper. Report a measured outcome including neutral or inconclusive where the data warrants it. Run the card check with FAST_CHECK_MEASUREMENT_EVIDENCE set to the comparison manifest. The manifest names the UTC window objects, each baseline/deployed pair and the reported result. A fixture run alone provides no deployed acceptance.
