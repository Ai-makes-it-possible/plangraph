# DECISION-CLOSE-NEEDS-FINISHED-DEPENDENCIES

- plan_source. Supplied item plangraph:DECISION-CLOSE-NEEDS-FINISHED-DEPENDENCIES, priority 8, review tier high. SHA-256 be4af6cf7df1c8a654c7fac62f235d37265da96871f54c3cd3076306a87edd81 of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. f97e531203f9017fd25c8b8ed7c310a240705fbb0d2f60a73dd1931e21c98f29
- tree SHA-256. 99c7d5fe7a422da0617a60bcc3e0de71830faa96094b66f132be36998fc2995e
- evidence_after_deploy. Capture the fixture close refusal and the successful retry, plus the train-claim control. Production rollout follows the ordinary Keeper release procedure.

## Objective

Decision-authorized lane closure requires every dependency to be done.

## Decision sources

The supplied item and the keeper decision-close guide require completed dependencies. The Python entry points on this base are `store_close.py::CloseMixin._close_on_decision` and `store_decision_close.py::close_decision`. Both call `store_review.py::ReviewMixin._require_live_evidence` with the freshly read item inside the write transaction. `store_worker_helpers.py::WorkerGuardsMixin._claim_train_for` can return None, False or a train witness. Only None denotes completed ordinary dependencies.

## State and ownership

Check the current edge and item rows under the same transaction as the close. A missing dependency, any state other than done, or an unmet explicit deployed edge refuses with the blocking keys. Use a request-local, restored-on-exit scope keyed by store and item around the two close functions, and enforce the guard at their shared locked live-evidence boundary. A refusal writes no state, evidence or close event. Preserve the original permission, state, proof and transaction fences.

## Call paths

Install the close guard from `decision_reads.rs::install` for both decision sources, including direct decision references and the legacy batch close used by apply_ops. The decision readers are concurrently changing on codex/batch-decision-python-readers-1331. Reconcile at `install` and the two close function boundaries after rebasing. The brief's decision_close.rs is absent on this base.

- E1. Keeper close_on_decision and apply_ops against the native daemon.
- E2. Keeper claim against an accepted open train.

## Reuse

Reuse the dependency state query shape in `store_worker_helpers.py::WorkerGuardsMixin._claim_train_for` and explicit deployment eligibility in `deployment_graph.rs::requirements`. Keep the train exception in the existing claim path.

## Tests

- X1. E1, changed. cargo target keeper_decision_reads::single_verbs_read_before_their_lock. Asserts B1's observable result. A claimed or in-review lane with valid decision proof and an unfinished dependency in an accepted open train is refused with the dependency key. The same close succeeds after the dependency reaches done.
- X2. E2, preserved. cargo target landing_settlement::keeper_claims_from_accepted_open_train_and_releases_on_drop. Asserts B2's observable result. A lane can still claim against the accepted train and uses its pinned base.

## Non-goals

Merge-evidence closing, review and train admission policy stay outside this change.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A claimed or in-review lane with valid decision proof and an unfinished dependency in an accepted open train is refused with the dependency key. The same close succeeds after the dependency reaches done. | X1 |
| B2 | E2 | A lane can still claim against the accepted train and uses its pinned base. | X2 |

Mechanical check runs the exact existing cases listed in the card. Extend the changed cases before implementation and record their failing and passing results.

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
