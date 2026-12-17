# MEASURED-RUST-PORT-ORDER

- plan_source: Accepted pipeline plan v1.1, §5 F12, §§7 and 12; plan §5 F12, MAP2 S2 and §8 disposition, R7 §§4–6 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (stack on PYTHON-REMOVED-AFTER-EVERY-RUST-PORT and LAND-BUILD-TO-GREEN-TIMELINE if unlanded, under D-7251).
- card SHA-256: 4cde0b28bc2ec16f4fbb9053a0ad585e6f571aadcf1c5fe087e631d313aefb2f
- tree SHA-256: 9aa2fd402755340dbe372f519e897cf20539b95c8a16b2c5a866bf0a1c04a8c2
- evidence_after_deploy: Attach a redacted ranking with coverage, totals, unknown rows and the selected S2 item; verify the selected port and legacy removal through the S2 check.

## Objective

Rank eligible port-and-delete work under S2 by its observed critical-path delay and billed delivery cost.

## Decision sources

R7 §§4–6 identifies candidates and duplication, while `rust/worker-core/src/retired.rs::regressions` checks declared retirements. S2 (PYTHON-REMOVED-AFTER-EVERY-RUST-PORT) owns the authoritative twin/retirement inventory and an exact-path Rust parity check. Use its declaration IDs as candidate IDs. T1 (LAND-BUILD-TO-GREEN-TIMELINE) produces path-attributable delivery stage intervals and coverage; use the existing attempt receipt associated with each interval for verified billed cost. Define the offline bundle input as version 1 JSONL with a frozen 30-day UTC window, inventory revision, candidate ID, stage interval and attribution ID, attempt ID, billed amount or unknown, and coverage/missing reason. The operator pairs T1 and S2 exports with the exact receipt revision when building this bundle. This is a ranking of observed contribution, without a claim about causal savings.

Rank descending by nonoverlapping critical-path seconds, then by attributable billed cents and stable candidate ID. For shared overhead, split by counted eligible attempts only when the denominator is known; roll up each receipt once. List candidates with insufficient evidence and their coverage in an unranked section. Lines of code and churn remain context fields. The first ranked row is the next S2 port proposal. A port gets a specific card with exact deletion paths, Rust callers, changed tests and matching docs when it is scheduled through S2.

## State and ownership

The command reads a supplied bundle, deduplicates interval and attempt identity, returns sorted evidence and owns no scheduler, retirement state or claims. Replays produce the same order. Invalid provenance refuses before publishing a ranking. A missing cost remains unknown. Dry use and failure leave the inventory untouched.

## Call paths

`plangraph throughput port-order --bundle DIR` reads and reports the ranking. S2 alone owns port entry points, the protected-base retirement rule and remaining-twin checks. For an actual selected port use `Python-Edit: D-7250` for deletion or the one legal Rust dispatch line, and `Gate-Edit: D-7247` where a protected gate changes.

## Reuse

Use `rust/plangraph-cli/src/throughput.rs` report dispatch, its existing cost and coverage conventions, and `rust/worker-core/src/retired.rs` inventory. MAP2 lists S2 slices `a1f1c5c15`, `b6efe86ca` and `00d30241a`. Those belong to S2, whose accepted head supplies the port inventory.

## Tests

- `port_order_uses_time_cost_and_stable_tiebreaks` drives the throughput command with overlapping and duplicated intervals, equal delays and different billed costs, and a stable exact tie.
- `port_order_exposes_missing_evidence_and_refuses_wrong_revision` drives the same command with absent costs, unmapped paths and incorrect inventory revision. This command is absent on main. The selected port's Rust parity and old-twin refusal are tested by S2.

## Non-goals

A separate porting queue, per-file rewrites chosen by line count, deletion outside S2, or a new source of cost truth.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test port_order`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: none (S2 owns the ordered implementation work and has its own predecessor)
