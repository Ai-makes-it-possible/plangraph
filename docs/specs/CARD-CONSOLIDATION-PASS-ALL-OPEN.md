# CARD-CONSOLIDATION-PASS-ALL-OPEN

- plan_source. Supplied keeper digest for `plangraph:CARD-CONSOLIDATION-PASS-ALL-OPEN` in batch sb19-1102. SHA-256 of the reviewed input ed3e8c8d4a5c68242d7a335562dba999355319c563b2dae45586b76622c7f1ee
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. a92225d53c63820a1d40ed201ac0e35cf757b748459f50e63c043c8276be4311
- tree SHA-256. 964986cb5e598e9e9bd5b05348fa6e4ea4a0ab13108ae39e5ca523ed78721888
- evidence_after_deploy. Record the canonical table, before and after open counts, single batch receipt and a real define response with the shared policy.

## Objective

Consolidate duplicate open lanes through one audited router batch and require an explicit answer on high-similarity definitions.

## Decision sources

**Claim status: UNCLAIMABLE.** ITEM-SUPERSEDE-GATE native create path and verified integration scope required. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

D-6386 and D-6389 direct a read-only planning pass across a frozen snapshot. LE-CONSOLIDATION-PASS covers lesson items; reuse prior dispositions where they remain valid. The supplied examples establish that root cause and owned capability, including acceptance obligations, identify a duplicate. Title similarity only proposes candidates. ITEM-SUPERSEDE-GATE is the sole owner for transactional similarity scoring and disposition. It defines the shared Jaccard score, threshold, sorted qualifying replies and bound acknowledgments. The top-three define response is a presentation of its ranked list. Keep every qualifying match available for complete dispositions.

## State and ownership

Produce a table with canonical key, duplicate keys, reason, done lines to fold, expected revision and proposed final edges. Use the existing twelve-entry list as candidates once supplied. A routing reviewer confirms dispositions. Apply one atomic router batch and read back each cancelled record's survivor. A survivor must stay live and retain valid dependency edges. Reconcile before and after counts against accepted dispositions and concurrent state. Use the existing batch base sequence check under the Keeper transaction. Identify the canonical survivor and its carried done lines in each audited cancellation. Presentation may show three candidates first while preserving exhaustive acknowledgments. Default mapping is `duplicate_of` to the owner's supersession disposition for an existing duplicate and `not_duplicate` to its per-match distinct disposition, subject to the operator agreeing the input names and direction for proposed creates.

## Call paths

Use the open snapshot for the clustering artifact, `rust/plangraph-cli/src/router_batch.rs::run` for router orchestration, and the live `src/plangraph/keeper/api_routes.py::_apply_ops` transaction. Current authoritative creates use `src/plangraph/keeper/store_create.py::_create`. `rust/plangraph-cli/src/keeper_define.rs::run` is only a check client. Activation requires ITEM-SUPERSEDE-GATE's production define, import, edit and batch integration to land. Bind the presentation and dispositions there, with real HTTP create tests and a concurrent definition case.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Reuse the ITEM-SUPERSEDE-GATE score, threshold, transaction, identity, retry and complete disposition behavior. Use the existing audited router batch and attached candidate table. The consolidation item adds no similarity module.

## Tests

Executable closure tests will be bound in the activation amendment after the prerequisites land.

## Non-goals

Keep consolidation disposition under router authority. Related slices can retain separate contracts when their owners or acceptance differ.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep the implementation unclaimable until the verified owner paths and closure checks are bound in the card and tree. | judged: prerequisite path missing or authority pending / prerequisite landed and this card amended / owner route and affected tests in the amended packet |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - ITEM-SUPERSEDE-GATE native create path and verified integration scope required' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment replaces this packet's scope and check with the verified implementation and production tests. Restore closure cases for actual repeated-title create and accepted explicit disposition, duplicate-to-survivor behavior without a second live definition, and atomic consolidation with preserved done lines and stale-base refusal.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which user-facing disposition spelling should the define response accept? Options are expose the shared native dispositions directly or map the original digest’s words onto them without changing the owner’s storage. Default is one presentation adapter after the owner contract is reviewed.
- Q2. Where is the original twelve-candidate artifact? Options are use the retained routing copy or recreate proposals from a pinned snapshot. Default is recover the routing copy before an authorized consolidation.
