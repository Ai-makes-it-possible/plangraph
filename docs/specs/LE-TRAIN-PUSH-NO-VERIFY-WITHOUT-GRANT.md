# LE-TRAIN-PUSH-NO-VERIFY-WITHOUT-GRANT

- plan_source. Keeper item `plangraph:LE-TRAIN-PUSH-NO-VERIFY-WITHOUT-GRANT`, supplied batch digest.
- base commit. `e75569ca387213a86155c6c1a8727b4f225d4b9a`.
- card SHA-256. `8106da91be0d7e327544d9a2e463967624d51c2445b11883fe9753dee55265ed`.
- tree SHA-256. `42d081b85624b710e5ccfd03a08b06d3468c12470c266181a1c6a13766cc38be`.
- evidence_after_deploy. Record guard refusals and allowed ordinary pushes against a local bare test remote, plus the supported active-grant fixture if routing confirms it.

## Objective

Refuse hook-suppressing pushes to protected lane destinations at the Bash tool boundary unless routing has granted that exact scope.

## Decision sources

- D-6623 and rule 3.55 (D-6356) motivate the control. Use the Rust evaluator specified by LE-TRAIN-PUSH-GUARD-VALIDATES-355-GRANT as a dependency. D-7266 and D-7267 supersede manual shared-train landing. Extant protected prefixes still need guard coverage, while current `codex/batch-*` writer refs need coverage as well. Current writer guidance already forbids bypass and Git config changes (skills/batch-writer/SKILL.md:90).
- The protected destination is the actual remote branch. Resolve it under Git push semantics for the effective repository, including explicit source/destination and implicit configuration. Normalize branch destinations to full refs. Evaluate exact destinations under `land/*`, `batch/*`, `lane/*`, `train/*` and `codex/batch-*`. Refuse a hook-suppressing push whose destination cannot be proven disjoint from protected scope. Detect the hook-suppression cases named in the item, including the long/short flag and effective hook path overrides. Take session and item from the hook host's trusted session context rather than values assigned inside the inspected command.

## State and ownership

The Bash guard owns the tool decision. The Rust checker accepts the original tool payload and effective workspace from the hook ingress. Use the existing refusal channel and preserve its exit convention. No new mutable policy state. A force push, mixed destination or unresolved protected destination is denied on the bypass path. Failure to start the evaluator or read authoritative scope denies. Ordinary pushes retain Git's normal pre-push checks.

## Call paths

In the guard-hook binary, declare the new module alongside rust/pg-hook/src/guard_hook.rs::bash_input and run the Rust policy on the bounded payload before replay to tools/hooks/bash_guard.py::main. Reuse rust/pg-hook/src/shell_argv.rs and the existing shared scanner. The canonical guarded hook runner remains the install entry. Use the checked shell syntax exercised by tools/hooks/bash_guard_rules.py::check_command and tools/hooks/bash_guard_rules2.py::scan as compatibility fixtures. The Rust guard must preserve command boundaries, account for supported nested shell contexts and treat an unresolved potentially protected push conservatively. Existing non-push rules keep running after the Rust decision. The checked-in writer guidance already has the correct refusal policy. The plan-order template has no checked-in match at this base. The routing owner removes any external copy.

## Reuse

Call the grant evaluator directly in Rust. Reuse Git's ref/config inspection and the existing hook input and refusal contract. Use a local bare repository to validate which destinations the fixture Git command resolves without contacting production.

## Tests

- `push_guard_refuses_ungranted_protected_destinations` drives the real hook ingress with the suppression cases across all protected prefixes, ordinary allowed pushes, and unprotected scoped pushes. Include nested commands, configured destinations and a mixed refspec.
- `push_guard_requires_trusted_scope_and_propagates_refusal` covers mismatched session/ref, unreadable authority, a force request and the routing fixture's valid ordinary scoped grant. Assert a rule 3.55 refusal and a routing direction.

## Non-goals

Changing the pre-push checks, minting grants, changing Git configuration and reviving train pushes are outside scope.

## Acceptance

Run the Rust guard tests after the evaluator dependency lands. Verify that an external plan-order template, if still live, directs refusals to routing.
