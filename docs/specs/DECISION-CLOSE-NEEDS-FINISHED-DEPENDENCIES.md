# DECISION-CLOSE-NEEDS-FINISHED-DEPENDENCIES

- plan_source. Supplied item plangraph:DECISION-CLOSE-NEEDS-FINISHED-DEPENDENCIES, priority 8, review tier high. SHA-256 8492c96fcb69695adf98dd2973a851c139252320d25451824ca0fc20e034122e of the Markdown from Objective through Open questions.
- base commit. 36a2a4fd6ea058e297043422407a084dab7cc8c3
- card SHA-256. 70281035e50c5db9912cee4ac81875ad8556e4f693197394a21c673e562a77af
- tree SHA-256. 3e5292aa1325a1a144151af447651e4661d45140b4ff6e19621fc64d3ac5dba8
- evidence_after_deploy. After ordinary Keeper rollout retain the refusal, successful retry and train-claim control receipts from authorized verification.

## Objective

Decision-authorized close requires finished ordinary dependencies and preserves the open-train claim exception.

## Decision sources

`store_worker_helpers.py::WorkerGuardsMixin._claim_train_for` returns None for completed ordinary dependencies, False or a train witness otherwise. `store_close.py::CloseMixin._close_on_decision` and `store_decision_close.py::close_decision` read the item under the write transaction before calling the shared live-evidence fence. The reviewed base has `decision_reads.rs`, without the incident’s separate decision_close.rs.

Fetched main 43b11372 adds spawner-claim bindings in the Python bridge and retains the decision close and train boundaries. Install alongside existing decision-read hooks.

## State and ownership

At the locked live-evidence boundary require `_claim_train_for` to return None; derive the refusal’s blocking ordinary dependency keys from the same transaction, including missing rows. Keep explicit deployed-edge checks wherever the existing claim/close code already applies them. Preserve original auth, state, proof and transaction fences. Use a scoped stack of retained Store object identity (PyObject pointer) and canonical item key, restored on success and unwind, so calls from review, waiver or answer cannot inherit another item or store’s decision-close rule.

## Call paths

In `decision_reads.rs::install`, wrap module attribute `plangraph.keeper.store_decision_close.close_decision` (the local import in `CloseMixin` resolves it on each call), bind `CloseMixin._close_on_decision` itself for both single verb and `store_ops.py::_run_op` apply_ops, and bind `ReviewMixin._require_live_evidence` with the matching scope check. Module function wrapping uses the callable binding without a class descriptor; class methods use the bridge’s `bind_method` convention.

- E1. Direct decision, explicit legacy close and apply_ops on the native daemon.
- E2. Keeper claim against an accepted open train.
- E3. Decision-close operator guide.

## Reuse

Reuse `_claim_train_for` and its ordinary dependency reads, the existing class bindings and request-scope cleanup. The docs guide states the same rule as the guard.

## Tests

- X1. E1, changed. cargo target keeper_decision_reads::single_verbs_read_before_their_lock. Asserts B1's observable result. Extend world.rs to seed an accepted open train with a real unfinished prerequisite and existing decision proof. Cover direct close and batched close, blocking keys and unchanged state/events, then mark the dependency done and retry both. Exercise non-close callers of the shared fence as controls.
- X2. E2, preserved. cargo target landing_settlement::keeper_claims_from_accepted_open_train_and_releases_on_drop. Asserts B2's observable result. Retain the accepted open train claim and pinned-base control.

Use the card command in the implementation checkout. Record the selected test count, red on the base, and green on the implementation. Offline fixtures use synthetic inputs.

## Non-goals

Review, waiver, answer, merge-evidence close and train-admission policy retain their existing rules.

## Acceptance

| ID | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Unfinished train-covered dependency refuses with its key, and the same close succeeds once the dependency is done. | X1 |
| B2 | E2 | Open train remains a valid claim path. | X2 |
| B3 | E3 | Guide states that close requires finished ordinary dependencies even when an open train covers them. | judged: documentation / names close and claim distinction / guide excerpt |

## Dispatch prerequisites

- Held at dispatch false

## Open questions

None.
