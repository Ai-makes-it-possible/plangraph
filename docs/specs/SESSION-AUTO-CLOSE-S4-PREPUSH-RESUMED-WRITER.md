# SESSION-AUTO-CLOSE-S4-PREPUSH-RESUMED-WRITER

- plan_source. Supplied keeper item plangraph:SESSION-AUTO-CLOSE-S4-PREPUSH-RESUMED-WRITER, batch sb13-1102, 2026-12-21 12.33 UTC. Brief SHA-256 3e877a3704b3561587b0539ced6326bd282df9be537d1538e94341fe95e7c300
- base commit. 38e38aaeec06debd679eec24dfd8741763d6d1ad
- card SHA-256. fb843a7985e5beb95251a3c4b33e9e2c03f0ed4b45853fc3b0e62f688abc268a
- tree SHA-256. 8adfc635381003a2565997671ab64f997774fdf9aa0a3cb9be85f9420ebec07b
- evidence_after_deploy. Required. Use an authorized lane fixture for the positive and negative push paths after gate release.

## Objective

Recognize a proved same-session fix round at the writer’s pre-push gate.

## Decision sources

D-6826 assigns gate authority to the writer-flow owner and requires a routing D-id. tools/hooks/pre-push:259 and tools/hooks/pre-push:264 run the Python trailer gate before dispatching the Rust open-PR command. On main, rust/pg-hook/src/pre_push.rs:108 classifies branch or launch-base shape for ancestry. It does not authenticate a writer. The ordinary-writer admission source is a prerequisite that the gate owner must land or identify with a reviewed head and route before this card is admitted.

## State and ownership

The prerequisite Rust gate owns ordinary writer identity and unknown-session refusal. It supplies the verified writer run, original session, lane, worktree, reviewed head and round from trusted local admission. Neither a trailer shape nor an environment flag can create that proof. In this slice a resumed writer presents the same admission and a matching acknowledged lifecycle receipt. Bind the pushed head’s ancestry to the reviewed parent and the exact findings pair. Refuse unknown, unbound, stale or unacknowledged evidence. No fallthrough or offline shortcut grants access outside ordinary admission.

## Call paths

- E1. Wire a resumed-writer arm into the prerequisite’s ordinary-writer decision in rust/pg-hook/src/pre_push.rs::run_with_prior_ci before remote or offline ancestry checks. This is the existing lane route through tools/hooks/pre-push:264 and tools/hooks/pre-push:538. The gate owner confirms the prerequisite covers every managed lane path before dispatch. Preserve Python trailer checking, fast-check verification and ordinary writer decisions.

## Reuse

Use the lifecycle owner’s public settled receipt reader from SESSION-CLOSE-RESUME-ON-FINDINGS as a Rust library dependency. Add the path dependency to rust/pg-hook/Cargo.toml and update rust/Cargo.lock. Consume the reviewed-head pair from SESSION-CLOSE-FINDINGS-CONTRACT. The Rust pre-push path owns this use and the trust policy. The data reader handles bound evidence.

## Tests

The renderer’s changed marker denotes a check affected by the implementation. The test status and tree label identify whether its function is new on this base.

- X1. E1, changed. cargo target pre_push::resumed_lane_writer_requires_a_matching_findings_receipt. Asserts B1's observable. New test in rust/pg-hook/tests/pre_push.rs. Drive the real lane pre-push command with the prerequisite ordinary-admission fixtures. Verify known ordinary and acknowledged resumed pass, unknown remains refused, and mismatched handle, lane, reviewed head or prompt refuses on both remote and offline paths.

## Non-goals

Keep the existing Python hook and its gate dispatch intact. Keep reviewer identity, routing approvals and overrides outside this slice.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Check the real lane pre-push behavior and confirm a denied session receives no bypass. Gate owner signs off on exact paths and accepted evidence source before rollout. | X1 |

Run the card’s check command: `cargo nextest run --offline --locked --manifest-path rust/Cargo.toml --no-tests=fail -p pg-hook -E 'binary(=pre_push) & test(=resumed_lane_writer_requires_a_matching_findings_receipt)'`.

## Open questions

- Q1. Which reviewed writer-flow gate provides ordinary identity and unknown-session refusal? A (default) Land the writer-flow owner’s prerequisite first and bind the tested integration to its typed source and exact path. B If a different gate is selected, amend and review this card’s scope and tests before dispatch. The branch classifier on the base supplies no identity. Hold dispatch until the prerequisite is resolved.
