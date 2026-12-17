# RESEARCH-GRAPH-SOURCE-CLAIM-LINKS

- plan_source: Accepted pipeline plan v1.1, §5 F3, §§7 and 12; MAP2 F3, R5 §2, R6 PG-US-02–04 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main after F1; use F1 canonical revision export when present).
- card SHA-256: a474a3dd4085e907ee19f4179166daad575d1e6203d767eedae8c4608c1e3fdb
- tree SHA-256: 5c3c45f44f2c15edf3a2e6e6d29eb22aea575c658169d38288d4704b7ffa92f5
- evidence_after_deploy: Replay a frozen task set from an argument-supplied bundle and attach relevance, obsolete guidance reuse, canonical revision and index revision summaries.

## Objective

Index evidence sources, claims, experiments and decisions by canonical ID in Omnigraph and verify authorized lookup by ID and link.

## Decision sources

R5 §2 and R6 PG-US-02–04 match the evidence parser in `rust/plangraph-cli/src/evidence/front_matter.rs`, the current identifier lookup in `rust/pg-ctx/README.md`, and the approved schema in `rust/og-memory/src/approved_schema.rs`. Extend the evidence CLI's front matter, `sources.jsonl` and `claims.jsonl` input. Its parser produces a versioned manifest with project, canonical IDs, canonical revision, visibility, active/revoked status, typed link targets and document locators. Sources derive IDs from the existing article namespace and source IDs, Claims from namespaced claim IDs, Experiments from the canonical article ID and Decision from the existing D-id at the accepted revision. Link Claim to Source, Experiment to Claim and Decision to Experiment. Reuse Decision nodes; reject dangling or conflicting IDs. Index nodes carry only approved public metadata. Private or unclassified records produce neither nodes nor traversable metadata.

The canonical evidence reader resolves source/article revision and access; its authoritative decision row comes from F1's accepted export, or the interim pinned decision bundle before F1 adoption. The principal must also be authorized in the current canonical source on each hydration and link traversal. Apply revocation or visibility change before returning IDs, links, digests, counts or snippets. Canonical failure or revision mismatch refuses that candidate. PG-US-04 returns both the authorized canonical revision and the matching graph commit for each result.

## State and ownership

Omnigraph remains the sole index. Its existing graph commit is the publication fence. One importer conditionally publishes the complete manifest against that commit, checks the read-back and retries conflicts from a fresh read without emitting duplicate links. Remove revoked edges and node visibility on the same mutation. A crash before publication leaves the old revision readable only after successful current authorization. Dry run prints counts with no mutation. Auth or validation refusal releases any temporary bundle handle and emits no private locators.

## Call paths

The existing `plangraph evidence` command adds `graph index --bundle DIR`, `graph lookup --bundle DIR --id ID` and `graph compare --bundle DIR`. The bundle adapter implements a canonical authorization check even for cached candidates. No graph lookup endpoint bypasses that check. The comparison replays a frozen task list with identical principal and evidence versions through ID/link lookup and the current lookup. Preregister a fixed set of 30 paired synthetic and authorized tasks for a maximum 14-day window. Hold corpus, principal, downstream context budget and verifier constant. Score relevance-at-five from blinded judgments, task success from fixed acceptance receipts, and actual reuse of revoked or obsolete guidance from judged plan/action outputs. Include useful historical explanation, absent links, conflicted authority and revised visibility while hydrating. Adopt this scoped index for the pilot if relevance improves by at least 10 percentage points, verified task success does not fall, there is zero unauthorized exposure or uptake of obsolete guidance, and p95 lookup time in executed receipts stays below 2 seconds. Drop on any exposure, harmful reuse, a task-success fall or a complete cohort with nonpositive relevance gain. Other results are inconclusive. Keep expected answers outside retrieval.

## Reuse

Use existing evidence validation, Omnigraph schema verification and conditional transaction/readback, and the identifier lookup recorded by `pg-ctx`. Use a fixed test transport; live evidence uses the argument-supplied bundle. R5's observed schema gap is confirmed against the pinned approved schema. Run schema change through the existing graph migration procedure only after independent evidence review.

## Tests

- `research_graph_ingests_manifest_once` drives index against the real graph client boundary with a fixture server and checks schema, references, duplicate replay, write conflict and read-back.
- `research_lookup_rechecks_canonical_visibility` drives lookup across an index hit, a changed visibility, revoked record, principal mismatch, and missing canonical state. Require zero unauthorized identifiers, links or counts.
- `research_comparison_binds_both_revisions` drives compare on frozen cases with relevant, obsolete and revoked guidance. Require both provenance fields per result and score both retrieval arms on the same cases. The new verbs and schema fail on main.

## Non-goals

Hybrid search, automatic claims extracted from papers, ranked memory, a second store, or a new decision authority.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p og-memory --test research_graph && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test research_graph`

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: EXPERIMENT-SCOPED-MEMORY-RECALL-YIELD (shared evidence CLI and Omnigraph code; live trial and index adoption remain separate decisions)
