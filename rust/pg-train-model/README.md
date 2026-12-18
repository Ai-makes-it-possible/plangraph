# Train selection model

This executable specification describes one repository's train actors. Each call
is an atomic step. The registrar records current part heads and their declared
parents. Review ACCEPTs bind a run to one exact part or train delta. Freeze takes
an ordered dependency-closed selection from the reviewed queue. Push binds the
selection to the base, head, tree and manifest used by replay. Arrivals remain
queued for the next selection. An unpushed cutoff closes only its own frozen
train, leaving the queue intact.

Dependency closure starts with the exact heads landed by earlier model trains.
A declared parent must be in that set or earlier in the frozen selection.
Production's Git ancestry check for parent heads already reachable from the
base is outside this model's scope, so externally landed parents do not
satisfy model dependency closure.

The publisher takes a successful replay, an accepted delta seat and a projection
of the full-host receipt for the latest attempt. The receipt verdict stands for
the shared host producer's checks, including Windows and the complete shard
matrix. The model leaves parsing, job names and the receipt wire format with that
producer. The evidence fixture treats these as protected actor inputs.

The merge step compares the published row with the current train, main tip and
latest full main run, and the latest train attempt. It advances the simulated
main tip in that same step. Main then needs a full green run for the new tip
before another freeze. The test permutations exercise arrivals, publication,
consumption, a new run attempt and main going red in every order.

The crate is a workspace member so affected Rust checks run the model and its
fixtures. The GO row is an in-memory value. Publishing or
consuming a live GO, the separate human authorization, actual timestamps and
rollout wiring are outside this model.

The [selection dynamics model](dynamics.md) exercises the scheduling actors
with deferral, overlapping paths, retry groups, and speculative candidates.
Its saved replay compares policies over trains 9 to 16.

## Campaign mode

Construct a campaign with `new_campaign` and its named pin, managed refs,
reviewed card, planner limits and protected review revision. Inventory records
initial batch order and exact dependencies. Admission attaches outside receipts
to those heads or records the early-inventory exception. Freeze takes a prefix
of whole batches. Red recovery retains dropped heads and descendant holds.
A repaired or rebound batch joins the tail with fresh exact-head receipts.
Rebinds use verified landings for replacement parents. Restart retains
committed facts and discards unsealed builder bindings.

The hand path requires a passing dry rehearsal, the reviewed single-key write
set, full checks and two independently witnessed outside families. Merging a
repair opens catch-up debt against the exact repaired main. Conflicts retain both
parents. If the publication hook refuses, the reconciled tip remains on the
staging pin and can support further repairs. Deployed split-size PASS closes the
hand path. The first successful beta landing expires campaign repair authority.

The generic and campaign modes of `Model` use `freeze`, `push`,
`observe_attempt`, `publish_go` and `land`.
Campaign push also requires the current published pin, authoritative manifest,
and successful exact-head review gate. GO and settlement recheck that authority,
the latest full attempt, and linked audit findings. Dependency digests use canonical
target, path and blob bindings. Compatible ordinary scopes retain votes across
base changes. Integration scopes need fresh coverage. Summary digests require
actual scope hunks, resolved dependencies and criteria to earn coverage.

Blind audits retain the original SHA, scope, class and seat versions across
replacement. Pending audits leave promotion available. A linked negative blocks
cut or settlement until disposition and opens a repair if it arrives after
landing. A confirmed HIGH raises coverage for the sampled class. Quota events
use model hours and record waits, seat versions and the earliest reset.

The red retry replay carries rules from the earlier dynamics model (234cf64c6
and df03e4ade). Stack splits, single-stack prefixes and repeat eviction counts
follow the main landing splitter.

## B2 and B6 handoff fixtures

B2's `fast-checks --verify-full` verifies the registered host, run, job, required
suites and report digest against the admitted evidence. The model fixture
projects the verified head and tree into the suite receipt and takes the train,
base, manifest and attempt association from trusted admission. Both head and tree
must match the pushed train before the model can publish a GO.

B6's rollout sequence takes the landed revision. The fast-forward fixture uses
the train head as that revision and exposes it only after `land` succeeds. A
red main blocks selection and settlement even with a green suite and an
accepted delta. When main recovers, settlement requires a row published against
the new main observation. For integration, settlement supplies the verified merge
SHA to B6, whose host scope and protected run token govern apply.

## Protected GO fixtures

The fixture uses saved synthetic rows from `plangraph router go-row` and
`go_key_block`. The keeper's GO-row checker validates delivered key scope.
Its decisions reader checks the exact D-id, project, pull request and head.

The simulated protected branch appends only to the snapshot the caller read
and refuses an occupied D-id. The retry uses a newly serialized D-id and
keeps the competing decision. The model records its GO only after read-back
proves the exact row and the authorization still matches the current evidence.
The production publisher owns D-id allocation and the fresh read of
`origin/main`.

Run the card check from the repository root with checkout Python available.
The protected GO fixtures require a plangraph binary built from the same
checkout in the same Cargo target directory.

```sh
cargo build --manifest-path rust/Cargo.toml -p plangraph-cli --bin plangraph && cargo test --manifest-path rust/Cargo.toml -p pg-train-model
```
