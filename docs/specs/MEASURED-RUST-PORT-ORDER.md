# MEASURED-RUST-PORT-ORDER

- plan_source: Accepted pipeline plan v1.1, §5 F12, §§7 and 12; plan §5 F12, MAP2 S2 and §8 disposition, R7 §§4–6 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (stack on PYTHON-REMOVED-AFTER-EVERY-RUST-PORT and LAND-BUILD-TO-GREEN-TIMELINE if unlanded, under D-7251).
- card SHA-256: e01c29e7cd23edb2b23e56871e081a5a63d44f8b4807b78c0c6ad16e0583a29c
- tree SHA-256: 715665940b79dabcceb84968a6b6a90c3d31e0ae217fa394e9caceab230146ed
- evidence_after_deploy: Attach a redacted ranking with coverage, totals, unknown rows and the selected S2 item; verify the selected port and legacy removal through the S2 check.

## Objective

Rank eligible port-and-delete work under S2 by its observed critical-path delay and billed delivery cost.

## Decision sources

R7 §§4–6 identifies candidates and duplication, while `rust/worker-core/src/retired.rs::regressions` checks declared retirements. S2 (PYTHON-REMOVED-AFTER-EVERY-RUST-PORT) owns the authoritative twin/retirement inventory and an exact-path Rust parity check. The S2 inventory has the four ordered TSV fields `Python module`, `Rust implementation`, `Python test`, `Rust test` (`rust/pg-policy/python-port-inventory.tsv:1` on S2's inventory slice `00d30241a`). Define `PortCandidateKeyV1` as the version plus those four normalized repository-relative paths in order, and use the exact Python module path and tuple as stable report keys. Carry the inventory commit and file digest separately. Parse the actual pinned inventory bytes, reject unknown/duplicate tuples, normalization collisions or mismatched digest, and check eligibility against the pinned S2 retirement selector, which describes patterns and exact paths (`rust/worker-core/src/retired.rs:22`).

T1 delivers one landed and one repair trace per evidenced mode, with missing stages (plan §3 T1, line 109). F12 adds `plangraph throughput port-order --assemble --bundle DIR` as the path-attribution producer. It joins observed blocking intervals from those trace records and the same underlying Keeper/CI/forge emitters over a declared frozen cohort. The cohort is all eligible Keeper work admitted, active or blocked within a preregistered 30-day UTC window, including abandoned, blocked and unlanded work with null landing SHA. Take the manifest from the pinned ready/event snapshot with run-mode coverage and distinct item, attempt and stage observation IDs. Keep blocked intervals with no attributable execution visible as unknown. Each stage has source revision and receipt identity, start/end timestamps, causal predecessor and blocker IDs, run/attempt binding and evidence for the actual executed path from recorded argv, test selection or checkout-bound path receipts. Build the observed chain from the stage receipts' explicit blocking predecessor links. Use the longest elapsed predecessor chain to each observed terminal or as-of blocked stage, preserve unknown stages as gaps, and count an overlapping span once per candidate after clipping to the frozen window. If equal measured chains have different candidate attributions, keep the disputed span ambiguous. Map an interval only when the observed execution and S2 tuple identify one candidate. A shared Rust path or test name alone may match multiple tuples. Mark any such interval ambiguous with its candidate set and reasons; do not infer attribution from changed-file lists, a landing SHA or a daily rollup. Versioned output rows bind cohort digest, inventory pin, candidate key or unknown, interval/attribution IDs, attempt identity, evidence source and missing reason. The existing throughput report starts with landing SHA rows (`rust/plangraph-cli/src/throughput/report.rs:10`), so the assembly must retain nonlanded cohort members independently. The operator supplies frozen raw evidence and private billing artifacts by argument.

Rank descending by nonoverlapping critical-path seconds, then by attributable billed cents and stable candidate ID. The trusted billing producer is the operator's billing export from the provider/gateway finalized ledger (F2 authenticated settlement export where available), with immutable original invoice/statement provenance and authenticated export receipt. An `AttributableBillingV1` receipt binds issuer/account, invoice or finalized ledger revision, charge line ID, charged UTC timestamp, attempt or shared allocation group, exact currency and amount in integer minor units, settlement status, source artifact digest and any adjustment relation. The importer validates it against the pinned billing export and deduplicates by issuer/account/charge line identity, rejecting conflicting duplicates. Apply adjustments only from separately identified authoritative lines referencing the original. Convert using the operator-supplied pinned finance rate table with source digest, currency, charge UTC date and exact rational rate to USD; round once to cents after aggregation and stable allocation. Same-currency USD needs no conversion. For shared overhead, allocate each receipt by the recorded eligible attempt counts only when the entire denominator is present, resolving rounding remainders by stable attempt ID. `attempt_outcome.rs:186` copies usage cost and `throughput/weekly.rs:174` computes subscription proration plus CI estimate. Those are diagnostic fields, without billing authority. At the preregistered evidence cutoff of seven UTC days after window end, put a candidate in the unranked section if it has no observed critical interval, any related missing/ambiguous interval, or any attributed missing, unfinalized or unconvertible cost. Verified no-charge evidence may yield zero. Identify gaps and coverage for every unranked row. Lines of code and churn remain context fields. The first ranked row is the next S2 port proposal. A port gets a specific card with exact deletion paths, Rust callers, changed tests and matching docs when it is scheduled through S2.

## State and ownership

The command reads a supplied bundle, deduplicates interval and attempt identity, returns sorted evidence and owns no scheduler, retirement state or claims. Replays produce the same order. Invalid provenance refuses before publishing a ranking. A missing cost remains unknown. Dry use and failure leave the inventory untouched.

## Call paths

`plangraph throughput port-order --assemble --bundle DIR` derives the versioned attribution evidence. `plangraph throughput port-order --bundle DIR` validates that evidence and billing inputs and reports the ranking. S2 alone owns port entry points, the protected-base retirement rule and remaining-twin checks. For an actual selected port use `Python-Edit: D-7250` for deletion or the one legal Rust dispatch line, and `Gate-Edit: D-7247` where a protected gate changes.

## Reuse

Use `rust/plangraph-cli/src/throughput.rs` report dispatch, the existing normalized UTC interval conventions, and `rust/worker-core/src/retired.rs` for retirement eligibility. The weekly estimate keeps its separate summary contract. MAP2 lists S2 slices `a1f1c5c15`, `b6efe86ca` and `00d30241a`. Those belong to S2, whose accepted head supplies the port inventory.

## Tests

- `port_order_assembles_blocked_and_unlanded_work_and_exposes_ambiguous_intervals` drives the assembler with a frozen landed, blocked and unlanded cohort and overlapping shared-path intervals. Verify one known attribution, a null landing SHA, a shared attribution gap and no rank for an affected incomplete candidate.
- `port_order_validates_pinned_inventory_tuple` exercises duplicate, changed-column, mismatched digest and reused Rust-path cases against pinned S2 fixture bytes.
- `port_order_requires_finalized_billing_at_cutoff` feeds authenticated charge, adjustment and rate fixtures to the ranking CLI. Verify deduplication, exact cross-currency allocation, cutoff, conflicting duplicates, missing rate and a usage-cost-only candidate remaining unranked.

- `port_order_uses_time_cost_and_stable_tiebreaks` drives the throughput command with overlapping and duplicated intervals, equal delays and different billed costs, and a stable exact tie.
- `port_order_exposes_missing_evidence_and_refuses_wrong_revision` drives the same command with absent costs, unmapped paths and incorrect inventory revision. This command is absent on main. The selected port's Rust parity and old-twin refusal are tested by S2.

## Non-goals

A separate porting queue, per-file rewrites chosen by line count, deletion outside S2, or a new source of cost truth.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test port_order`

Any protected gate change in this item requires `Gate-Edit: D-7247`.

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: none (S2 owns the ordered implementation work and has its own predecessor)
