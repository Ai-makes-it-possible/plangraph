# REVIEW-ROUTE-HELIUM-FIRST

- plan_source. D-7366 option b, with the D-7362 and D-7363 review preference SHA-256 72e920ced3853c6cb7dbdfb7a3df12f1b250f70fb834c5186581c7961448ff9c
- base commit. c8f476826839f2c6e1cbace480d9cfa4bcadbe2b
- card SHA-256. 2e8cbf6142c4bd748f0719eeb504bfbf4a36d0a7863e9d7cab49fddae2775db5
- tree SHA-256. fca7005ed1f82b2381dd3bc1f6e615fe3adb134c3939ea1779fa1582181fd138
- evidence_after_deploy. Record the landed candidate head, ordinary and protected preview receipts, the launch attempt order, and the queued fallback check and CI receipt.

## Objective

D-7758 sets the review order to Muse Ember on OpenCode Go, Muse Ember on Meta,
Gemini Hydrogen high while its quota is available, then direct Claude Sonnet 5.6
at high effort. The remaining admitted legs follow their prior relative order.
On ordinary cards SubQ follows them, ahead of only the Argon legs and the legs
outside the review order. The large-context SubQ path continues to cover
requests beyond the ordinary window.

Seat one family outside all writer families on cards without a credential part,
including high and witness-required reviews (D-7461, D-7758, D-7765).
A card with a credential part and a card with `required_review_pair` seat two
independent families using the required chain, and are refused when fewer than
two are admitted. Credential reviews keep the Claude availability lock.
Repository access, serving witnesses, quota, request bounds and harness
availability still govern admission.

## Implementation

- Update the planner's review order. Keep the native GPT seat on its existing
  medium-effort model and apply the existing gateway effort approval policy.
- Keep the direct Sonnet seat ID for existing records and serve Sonnet 5.6 at
  high effort. Both Sonnet model versions require test evidence for a counted
  pass. The split join validates native witnesses from either version.
- Preserve the explicit pair's two-family requirement and verify the GO
  result for healthy routes and missing chain legs. Preserve reader edges
  and their line numbers in split integration scopes.

## Evidence

Exercise the quota fallbacks and writer exclusions for ordinary and
credential cards, plus the required pair with and without the earlier legs.
Verify that a 5.5 or 5.6 pass without a test report is refused and that bound
split witnesses for both versions join. Check the changed source and affected
tests before recording the candidate head.
