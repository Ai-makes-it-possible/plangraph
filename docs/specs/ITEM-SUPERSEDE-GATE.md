# ITEM-SUPERSEDE-GATE

- plan_source. Keeper item `plangraph:ITEM-SUPERSEDE-GATE`; operator instructions in the brief and experiment rule 3.76 at `plangraph-data:router/DECISIONS.md:140` (D-6747).
- base commit. c4fac016f53388403c4d5daf184d54ef59524558
- card SHA-256. a032dffc154417f3d04c65679307faa77fc2439e2f3b769d9bdbf4aad8e8ca31
- tree SHA-256. 227af12c258b7394f0b2aa53997fa14ef047e0ec9b2752c546e965d3a724c08f
- evidence_after_deploy. Seven UTC days of deduplicated candidate pairs, dispositions and independently found misses. Re-query the historical cohort of 16 ready items and record each current disposition.

## Objective

Reject a superseded item at every dispatch door and require a disposition for each similar active definition before insertion or similarity-affecting edit.

## Decision sources

- The operator brief makes `supersedes` an editable directed item link and exposes its inverse as `superseded_by`. Read the current committed definition, canonical item keys and state. An exact key collision remains the existing validation at `src/plangraph/keeper/store_create.py::_create`. `corrects` is a separate existing relationship; do not repurpose its stored rows.
- At this base `src/plangraph/keeper/store_context.py::_claim_premise_facts` already folds `superseded_premises` and `superseded_contract` into stale checks. `rust/plangraph-cli/src/feeder/selection.rs::reconcile` already reads both fields. Preserve and prove both production paths. The ordinary stale override at `store_context.py::_stale_override` needs an operator disposition for explicit supersession: DEFAULT require a durable reconfirmation edit by the authorized owner before any later claim; alternative permit a separately scoped audited override.
- Missing source decision for comparable path sets. DEFAULT make validated repository-relative card `write_set` the optional authoritative list, use title and description when absent, and record which inputs were used. Alternative require every import to supply a structured list and migrate legacy rows. Never infer file paths from prose. `rust/plangraph-cli/src/keeper_define.rs` sends create fields and the store separately normalizes incoming definitions at `store_create.py::_normalise_create`; the brief supplies no guarantee of a path list on all doors.
- Experiment proposal, pending confirmation: lowercase word tokens from title and description with whole normalized path tokens from the chosen source. Use Jaccard overlap at a DEFAULT threshold of one half, show every qualifying active item ordered by decreasing score then key, and treat the same pair of definition revisions as one observation. After seven days (item brief), count shown pairs, supersedes answers, other dispositions and manually discovered missed pairs. Report counts and misses to the operator for the keep-or-embeddings decision. A proposal threshold is not measured evidence.

## State and ownership

Keeper owns the forward edge and durable dispositions, scoped to both keys and their definition revisions. Derive the inverse from current edges; no independent inverse writes. `distinct` acknowledges only that pair and revision, `depends_on` records the canonical dependency, and `supersedes` records the canonical edge. Recheck under the store write boundary so a competing definition cannot make a decision stale. Dry-run returns matches and writes nothing; failure leaves definitions, events and leases unchanged. DEFAULT refuse self-edges, cross-project edges and cycles, and stale acknowledgments. Cancellation and reconfirmation remain audited state transitions.

## Call paths

- Place one Rust policy behind every server mutation boundary, including `store_create.py::create_items`, `::import_items`, `::_create`, `::edit_definition`, `::_edit` and `api_routes.py::_apply_ops`. Trace direct define/edit, apply_batch, md-sync and plan import to the shared mutation before sizing. Under D-7207 port the affected mutation bodies to Rust and delete replaced Python after switching callers. The frozen Python client is not an authoritative validation point.
- Recheck explicit incoming edges where `store_verbs.py::_prepare_claim`, `::_commit_claim` and `::_claim_batch` trust eligibility at the lease fence. Project `superseded_by` into the ready response used by `feeder/selection.rs::eligible`. Keep existing premise checks and add proof they reach every production claim and pick.

## Reuse

Reuse canonical Keeper key/definition normalization, the claim staleness facts, and the existing feeder eligibility predicate. Match once per definition mutation rather than running similarity in the feeder.

## Tests

- `keeper_supersession_blocks_claim_and_feeder` creates a successor through define, asserts both legacy premise refusal and explicit link refusal at claim and native pick, then exercises audited reconfirmation and cancellation. The explicit link assertion fails on the base; use existing premise protection as a positive control.
- `keeper_similarity_requires_bound_dispositions_on_all_writes` drives define/edit, batch preview/apply, md-sync and plan import against an active near copy. Assert failure includes the canonical match, no partial change, successful retry with exhaustive dispositions, and a new refusal after concurrent revision change. The base has no cross-item match decision.

## Non-goals

Embedding implementation, fuzzy feeder dispatch decisions, changing the `corrects` relationship and rewriting completed history are outside this item.

## Acceptance

Confirm comparable file facts, overlap and override defaults, confirm ownership after any Keeper port that changes these doors (including PR #1483 for batch), and size a closed Rust mutation/claim inventory. This draft authorizes no code paths until those decisions are supplied.
