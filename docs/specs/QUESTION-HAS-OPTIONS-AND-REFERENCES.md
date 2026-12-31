# QUESTION-HAS-OPTIONS-AND-REFERENCES

## Reference resolution after rehome

- plan_source. Operator-supplied item plangraph:QUESTION-HAS-OPTIONS-AND-REFERENCES in the spec-af-2 brief (priority 9, high review). SHA-256 16bac863af602c6cba64288d7f1ae99fd0d685e69ed18d2370e37790e75b5e5f (exact supplied title text).
- base commit. 61caf028cf076d466becc73344529453840f04ec
- card SHA-256. 54f1d0fa8757536f573ee1ab0896c73d11a6c80387031a41f9c78bcab0bb5b59
- tree SHA-256. 45e45c3b2a8bb03206aca3e90ae7cdb3aeac82177cbe4b51a37a5209c5e158cf
- evidence_after_deploy. Read back the next live question's full parts and verify a batch containing a refused create, legal rehome and question edit uses the destination's reference.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Check the openability of a question's reference in the project where its edit actually commits.

## Decision sources

`449f75c43` landed the rules and reporting. At the pinned base, `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/keeper_rules/question.rs::observe` still reserves speculative creates in `rows`, then suppresses destination lookups. `src/plangraph/keeper/store_ops.py` rolls failed operations back and continues.

## State and ownership

Keep the unlocked lookup phase. For later question edits, collect same-batch old/new project contexts reachable via the declared rehousing chain, including a rehome whose destination is only speculatively occupied. Read references within the existing request budget. Under the Store transaction, select facts by the key and scope actually resolved for the edit. If the applicable observation is missing or timed out, preserve the existing unknown/refusal behavior. A real occupied destination continues to use the source context when the rehome fails.

## Call paths

- E1. `keeper_rules/question.rs::observe` → batch operation savepoints → `check_edit` against the resolved item key.

## Reuse

Preserve `choices.refs`, the shared question rules, old-question reporting and the page's unverified state. Extend the installed Rust Keeper hooks. Append the repair to the existing change and capability fragments for this item.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_policy::refresh_preview::python::keeper_rules::question_tests::batch::refused_create_does_not_poison_a_later_rehomed_question. Asserts B1's result. Use an unqualified PR that exists in the destination alone. The create rolls back and rehome plus edit pass. A successful create and a genuinely missing applicable reference exercise the opposite outcomes.

## Non-goals

The form, answer delivery and earlier question checks already live on main.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A failed speculative create cannot hide a reference in the successfully rehoused item's project. | X1 |

The card's check command passes.
