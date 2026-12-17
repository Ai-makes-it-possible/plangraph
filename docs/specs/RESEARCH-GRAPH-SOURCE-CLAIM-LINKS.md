# RESEARCH-GRAPH-SOURCE-CLAIM-LINKS

- plan_source: Accepted pipeline plan v1.1, §5 F3, §§7 and 12; MAP2 F3, R5 §2, R6 PG-US-02–04 and plan review r1–r3.
- base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (common F3/F4 base after F1 and public-memory prerequisites; stack on the last integrated predecessor head if unlanded, under D-7251).
- card SHA-256: 8a5ea39bc11669d40635b852a5ece51b187361ed758747882cfba107ea03314d
- tree SHA-256: b9352da6601387785ba3ea850ceed20794be60eb259747439fc8dbc96640e8a1
- evidence_after_deploy: Replay a frozen task set from an argument-supplied bundle and attach relevance, obsolete guidance reuse, canonical revision and index revision summaries.

## Objective

Index evidence sources, claims, experiments and decisions by canonical ID in Omnigraph and verify authorized lookup by ID and link.

## Decision sources

R5 §2 and R6 PG-US-02–04 match the evidence parser in `rust/plangraph-cli/src/evidence/front_matter.rs`, the current identifier lookup in `rust/pg-ctx/README.md`, and the approved schema in `rust/og-memory/src/approved_schema.rs`. Extend the evidence CLI's article, `sources.jsonl` and `claims.jsonl` importer to emit versioned candidate records with project, canonical IDs and revision, typed links and locators. `rust/plangraph-cli/src/evidence/front_matter.rs:4,82` projects article metadata and has no access authority. Take effective visibility and revocation only from the current-state producer specified below. Sources derive IDs from the existing article namespace and source IDs, Claims from namespaced claim IDs, Experiments from the canonical article ID and Decision from the existing D-id at the accepted revision. Link Claim to Source, Experiment to Claim and Decision to Experiment. Reuse Decision nodes; reject dangling or conflicting IDs. Index nodes carry only approved public metadata. Private or unclassified records produce neither nodes nor traversable metadata.

Add the `evidence_access` resolver to the trusted evidence service on F1's authenticated Keeper ingress. The evidence publisher maintains versioned `EvidenceAccessV1` rows in the existing protected canonical evidence repository under `access/<project>.jsonl`. Each JSONL row carries version, project, canonical ID, exact content revision, visibility (`public`, `restricted` or `unclassified`), state (`active` or `revoked`), authorized principal IDs for restricted rows, and policy revision. Only a protected publication may change the configured canonical ref, including revocations. The service deployer binds the repository/ref and maps caller identity through the existing Keeper principal resolver with no request-supplied overrides. Read the current protected ref from the configured authority on each index or lookup request, resolve all targets and traversed edges in that one snapshot, and recheck the ref before publishing/returning the result. A moved or unavailable ref, duplicate/missing record, denied viewer, revoked entry or unmatched content revision refuses the candidate with no exposed IDs, links, counts, digests or snippets. A supplied bundle or stale cache has no authority even if it once held a public row. The resolver returns the ref SHA and policy revision with the authorized content revision. Decision content uses F1's accepted revision export. Only active public rows go into Omnigraph; PG-US-04 returns verified canonical revision and matching graph commit for each allowed result.

## State and ownership

Omnigraph remains the sole index. Its existing graph commit is the publication fence. One importer conditionally publishes the complete manifest against that commit, checks the read-back and retries conflicts from a fresh read without emitting duplicate links. Remove revoked edges and node visibility on the same mutation. A crash before publication leaves the old revision readable only after successful current authorization. Dry run prints counts with no mutation. Auth or validation refusal releases any temporary bundle handle and emits no private locators.

## Call paths

The existing `plangraph evidence` command adds `graph index --bundle DIR`, `graph lookup --bundle DIR --id ID` and `graph compare --bundle DIR`. The bundle adapter implements a canonical authorization check even for cached candidates. No graph lookup endpoint bypasses that check. The comparison replays a frozen task list with identical principal and evidence versions through ID/link lookup and `pg_ctx::nav::navigate` (`rust/pg-ctx/README.md:46–56`). Before any runs the trial coordinator freezes a versioned mapping of task ID to canonical ID/link request, exact control query and query kind (qualified symbol, file, rule or keeper key), index commit and index identity, pinned corpus and principal, expected canonical result IDs and a versioned location-to-ID map. Build the control index with the existing pinned `pg-ctx nav-build` entry. Both arms map only authorized results to the same canonical IDs in observed order and deduplicate before scoring. The pinned control currently returns an error for an unresolved key (`rust/pg-ctx/src/nav/mod.rs:174–196`). Expose its pinned structured lookup result with `resolved=false` for an exact valid-index miss and keep the existing command/API wrapper's refusal behavior. The scorer records that miss as an empty ranked list. Build, commit or index errors remain refusal cases. Unmapped locations are unscorable and cannot count as hits. Missing pinned index or provenance refuses the comparison; keep expected IDs with the blind scorer. Preregister a fixed set of 30 paired synthetic and authorized tasks for a maximum 14-day window. Hold corpus, principal, downstream context budget and verifier constant. Score relevance-at-five from blinded judgments, task success from fixed acceptance receipts, and actual reuse of revoked or obsolete guidance from judged plan/action outputs. Include useful historical explanation, absent links, conflicted authority and revised visibility while hydrating. Adopt this scoped index for the pilot if relevance improves by at least 10 percentage points, verified task success does not fall, there is zero unauthorized exposure or uptake of obsolete guidance, and p95 lookup time in executed receipts stays below 2 seconds. Drop on any exposure, harmful reuse, a task-success fall or a complete cohort with nonpositive relevance gain. Other results are inconclusive. Keep expected answers outside retrieval.

## Reuse

Use existing evidence validation, Omnigraph schema verification and conditional transaction/read-back through the new `og-memory` library adapter. Update `rust/plangraph-cli/Cargo.toml` and `rust/Cargo.lock` for that dependency. Extend the production schema and `rust/og-memory/tests/fixtures/memory-v1-approved.pg` together and keep `production_schema_capabilities_match_approved_fixture` exact (`rust/og-memory/src/approved_schema.rs:89`). Use the identifier lookup recorded by `pg-ctx`. Use a fixed test transport; live evidence uses the argument-supplied bundle. R5's observed schema gap is confirmed against the pinned approved schema. Run schema change through the existing graph migration procedure only after independent evidence review.

## Tests

- `research_lookup_refuses_old_public_bundle_after_revocation` drives index then lookup through the authenticated current-state resolver, advances the protected fixture ref to a revocation and retries against the old public bundle and graph hit. Expect no identifiers or counts. Cover modified principal, a forged bundle access row, unavailable authority and a ref move during hydration.
- `research_comparison_uses_frozen_control_queries_and_common_ids` drives the real pinned `pg-ctx` control with symbol, file, rule and keeper-key cases, including no matches, and compares common authorized result identities. An index revision or query-map mismatch refuses the run.

- `research_graph_ingests_manifest_once` drives index against the real graph client boundary with a fixture server and checks schema, references, duplicate replay, write conflict and read-back.
- `research_lookup_rechecks_canonical_visibility` drives lookup across an index hit, a changed visibility, revoked record, principal mismatch, and missing canonical state. Require zero unauthorized identifiers, links or counts.
- `research_comparison_binds_both_revisions` drives compare on frozen cases with relevant, obsolete and revoked guidance. Require both provenance fields per result and score both retrieval arms on the same cases. The new verbs and schema fail on main.

## Non-goals

Hybrid search, automatic claims extracted from papers, ranked memory, a second store, or a new decision authority.

## Acceptance

Run the card check from the repository root. All named cases must run and pass.

`cargo test --manifest-path rust/Cargo.toml -p og-memory --test research_graph && cargo test --manifest-path rust/Cargo.toml -p plangraph-cli --test research_graph && cargo test --manifest-path rust/Cargo.toml -p og-memory --lib production_schema_capabilities_match_approved_fixture && cargo test --manifest-path rust/Cargo.toml -p pg-ctx`

Changes to protected Keeper policy paths carry `Gate-Edit: D-7247`.

The sibling card and tree name the complete write set and test targets. Use synthetic fixtures. A private evidence bundle stays outside the checkout and is supplied by argument. Attach a redacted summary with revisions, counts and outcomes.

Ship with: EXPERIMENT-SCOPED-MEMORY-RECALL-YIELD (shared evidence CLI and Omnigraph code; live trial and index adoption remain separate decisions)
