# CLONE-BASELINE-REFUSALS-SHOW-ONLY-NEW

- plan_source. Supplied keeper digest for `plangraph:CLONE-BASELINE-REFUSALS-SHOW-ONLY-NEW` in batch sb19-1102. SHA-256 of the reviewed input db44491e39e198b57446d79fb80230d1aeb1907a466d72d94e59a9066d24dc8f
- base commit. 00bd13543ca9aec5582899148e1b9d3462cb3acd
- card SHA-256. 7022ba2476f9900f387705f50ccec4e3f423a968fdd694b5e605d14b98a9e69f
- tree SHA-256. 1afeede30d78eeb005d2eba1cd3e56bfd9546cb23a09dbd3c2cfd9720e52b5b2
- evidence_after_deploy. Capture the owner merge helper output for 30 known clone pairs and one new pair, and verify a known-only merge passes.

## Objective

Emit one refusal per new clone pair and one aggregate count for previously baselined pairs on the merge path.

## Decision sources

**Claim status: UNCLAIMABLE.** Identify and verify the existing clone checker and merge helper owner. The card stays out of READY until the owner lands the prerequisites and the packet is amended.

The supplied digest identifies the legacy checker module and its merge helper. Neither checker nor caller is tracked at this repository base and no matching history appeared in reachable refs. The fixture and integration require the owning checkout and main revision. D-7207 governs Rust implementation if this repository owns the replacement.

## State and ownership

Read the old baseline used at merge and canonicalize pair identity with the owning checker. Classify and count previously accepted pairs once by canonical pair. Print REFUSED details only for new pairs, and print a single known count. A merge with only known pairs exits successfully. Keep any intentional baseline regeneration outside the decision for the same merge, so regeneration cannot admit a new pair.

## Call paths

Run the existing checker at the real merge helper’s baseline comparison step. Verify ordinary reporting and explicit regeneration modes. This checkout does not establish the owner or a production path.

- E1. Verify the prerequisite and amend the implementation packet before releasing the claim hold.

## Reuse

Preserve the existing detector, pair canonicalization, baseline equality and merge refusal behavior in the verified owner’s Rust implementation.

## Tests

Executable closure tests will be bound in the activation amendment after the prerequisites land.

## Non-goals

Preserve the baseline contents, pair-detection rules and refusal of newly detected clones.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Keep the implementation unclaimable until the verified owner paths and closure checks are bound in the card and tree. | judged: prerequisite path missing or authority pending / prerequisite landed and this card amended / owner route and affected tests in the amended packet |

Run the card check from the checkout root.

```sh
if true; then printf '%s\n' 'UNCLAIMABLE - identify and verify the existing clone checker and merge helper owner' >&2; exit 1; fi
```
The failing readiness command is intentional. The activation amendment replaces this packet's scope and check with the verified implementation and production tests. Bind a Rust merge-path fixture with 30 known pairs and one new pair and a known-only fixture. The first prints one REFUSED detail, count 30 and a failing status. The second succeeds.

The heldout check carries the same hold. At activation replace it with an independent regression for this card’s declared risks and require a named passing result.

## Open questions

- Q1. Which repository, base and helper own this checker today? Options are amend the item to the external owner and make the change there, or port the owner detector to Rust through a plangraph command and update the helper with its owner. Default is obtain the owner checkout and hold implementation until the real write set can be verified.
