# LE-CHATGPT-MAIN-CANNOT-START-WRITERS-INSIDE-ITS-OWN-SANDBOX

Route attended writer requests to the existing host-side spawner

- plan_source. Supplied sb14-1102 item brief and the sb14f-1102 review order. Reviewed item specification SHA-256 60b89f3eab17f09f1aa7ad015e70035031a8d9b8944293e87d6f11f6ce1d6cc3.
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. 0d4cf7c79dab5bb644cf5c3de5ff1dd04aa4451e494341dbf1c1e0f11400c7b0
- tree SHA-256. a7eab2a1a77ca740bc754706fdcd2f0ee8c378d7da14a617fff49913ab437554
- spec format. typed-facts
- evidence_after_deploy. From the attended caller submit one normal writer request for the authorized workstation guest. Record its host-side native-tools sandbox result, accepted run ID, bound worktree, first commit and recorded refusal for an unavailable service.

## Objective

Let chatgpt-main start a normal sandboxed native writer through the authorized host spawner and retain its first-commit proof.

## Decision sources

D-5845, D-7046, D-7047, D-7088 and rule 3.110(4) are the supplied authority references. The failing launch is in the attended wrapper outside this checkout. At the base, `rust/pg-spawnd/src/tools.rs::dispatch` already passes spawn requests to `rust/pg-spawnd/src/spawn.rs::spawn`, and sandbox failure before worktree creation is covered at `rust/pg-spawnd/tests/native_tools.rs:109`. The wrapper owner supplies the authorized service binding and production readback.

## State and ownership

The external attended wrapper owns request submission. The registered spawner owns ordinary admission, tool probing, per-writer sandbox and run records. Correlate the request, selected worker, resulting run and first commit using the recorded identities. An unavailable or refused service leaves a diagnosed refusal.

## Call paths

Use the registered host service through its authorized caller route. The wrapper owner verifies that its installed invocation reaches the service and that native tooling is probed on the selected host. The service owns admission under its existing permission model.

- E1. Authorized host-side admission and run readback.

## Reuse

Use the service dispatch and the existing native sandbox preflight in `rust/pg-spawnd/src/native_writer_tools.rs::snapshot`. The external wrapper owner controls its deploy procedure.

## Tests

The base covers sandbox refusal. This repository card owns only the judged production readback.

## Non-goals

Source changes, new permissions and sandbox policy changes are outside this operational card.

## Acceptance

The wrapper owner attaches an accepted run, sandbox_ok=true from the launching host and the first commit on the admitted checkout. Record the invocation and the service response bound to the original request. The sole documentary scope is `docs/operations/spawner-remote-placement.md` for the approved external wrapper service binding, under owner authority. The owner records operational evidence on the Keeper item. The current card denies automated writes and deliberately fails its implementation check. Before publishing this card to the feeder's checkout, the router must flag the item for operator handling and verify its absence in the agent-ready inventory. The feeder requests that inventory in `rust/plangraph-cli/src/feeder/form.rs::ready_for_project`, and `src/plangraph/views.py::ready` applies the operator exclusion.

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The attended wrapper obtains a normal sandboxed writer and the run produces its first commit. | judged E1: external wrapper deployment / verify admitted run and first commit / host-side probe and run record |

## Questions

- Which registered spawner endpoint does the external attended wrapper already reach? Option A (default) would use its authenticated spawner service route and have the host owner wire the wrapper. Option B would request a separately managed spawner service deployment with the same admission contract. Record its owner and path before release.
