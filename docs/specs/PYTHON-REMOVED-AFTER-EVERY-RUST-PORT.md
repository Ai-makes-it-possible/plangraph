# PYTHON-REMOVED-AFTER-EVERY-RUST-PORT

plan_source: PLAN-pipeline-2026-12-17.v1.1.md S2 (SHA-256 84acacde171b9014d9b0e5a8fccbb38afa99f5080e88057b1c85e2979b37b79c)
base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 88a07d040e03ad596f496c0c728b3bac6b418046b6512c09d063cbb6d9ab6e5e
tree SHA-256: edd8b8170a36da997440bffcab7e670068aefa09eec707d2ec35db46185be8ba
evidence_after_deploy: Attach committed port-retirement replay results for both installed hook and required CI, with old and Rust caller parity summaries and the unresolved historical inventory.

## Objective

Require a Rust port to retire its Python twin and preserve behavior through the Rust caller in the same change.

## Decision sources

- Start stacked on the pushed S1 (`DUP-GATES`) head when unlanded, under D-7251. The recorded main commit is the evidence floor and is not the S2 integration parent. The dispatcher records the actual predecessor SHA and revalidates the delta after a move. Once S1 is landed and deployed, start from green main carrying that schema. Plan §3.5 S2, §7, MAP2 §1 and §2, and review r1 B13 govern scope. Fold the B9C surviving-twin inventory into S1's existing catalog as owned debt. S1 produces the committed schema and the required CI/hook command.
- For a full port, bind the S1 capability ID, the matching public identity, Python source and old test nodes, Rust owner, actual Rust caller, caller parity targets and paths retired in the committed change. Retain the existing `Ported-From` and `Ported-Test` trailers as corroborating paths and compare them to the registry delta. The existing `Python-Edit: port <capability>` grammar remains a language-gate input, while phase-one Python edits use `Python-Edit: D-7250` with a reason. Do not equate every authorized Python deletion with a completed port. Infer deleted Python paths as retirement candidates only when the commit/registry binds them to the replacement or existing port authority. An incremental adapter can target a distinct capability, name the surviving callers and stay explicitly incomplete. It cannot consume the old owner's public identity while keeping a second live implementation.
- Use qualified command, console or MCP identity first. For symbols match qualified same public name inside the registered capability boundary using S1 parser facts and the base/head export or caller change. Refuse an undeclared live Python twin when a Rust replacement claims that identity, including an untouched Python file inherited from main. Do not treat unrelated public names from different namespaces, imports, and true delegating adapters as twins. For declared-retired paths use committed file existence even if Git classified the change as a rename. Resolve imports, config, command registration and path references to their actual destinations. Reject residual references to removed implementations and tests, stale caller exemptions and absent Rust parity definitions.
- MAP2 lists `a1f1c5c15`, `b6efe86ca` and `00d30241a`. Cherry-pick their policy and fixture changes into the card scope, resolving against S1. Reconcile the crate-owned TSV from `b6efe86ca:rust/pg-policy/python-port-inventory.tsv` and the S1 seed as migration inputs, including the inventory's still-live caller cases. Record whether each old row is proven retired, remains debt, or expects an owning port. Keep one durable catalog and expose its rows through the report. Leave the unrelated site-resume functionality from the first cherry-pick with its owner.

## State and ownership

The protected base and proposed committed catalog provide authority and proposed facts respectively. Git supplies per-commit trailers and code, including merge conflict edits, and the final delivered tree supplies retirement and caller evidence. Evaluate the reviewed PR as a whole so commits inside it may stage a redirect and deletion, but a separately delivered PR cannot leave a completed port with a twin. The check and report are read-only and use the same validated facts. Missing committed inputs refuse. Test parity through the Rust caller in the required Rust suite against a pinned fixture derived from old behavior. Reports carry only verdicts and artifact digests outside the supplied bundle.

## Call paths

- E01. Run the same validator in S1's required CI and trusted installed pre-push route. Preserve the existing standalone language-freeze invocation in `rust/pg-policy/src/main.rs::run` and trailer authorization in `line_policy.rs::python_authorized`. Standalone language checks and the capability mode share one retirement evaluator. A relaunch or retry validates the requested exact range again.
- E02. The report and caller parity use the same registered owner and caller. The representative Rust caller fixture launches the command that owns the public identity, verifies old and Rust successful output and error/exit behavior, and probes the obsolete path and caller wiring directly. Candidate source and tests never act as approval authority. Deploy under the same protected policy protocol as S1 and test the S2-enabled policy artifact on the first candidate; future runs use the protected-base checker.

## Reuse

Adapt `00d30241a:rust/pg-policy/src/python_ports.rs::check`, `check_port`, `references` and `report`; use S1's schema, committed tree, and syntax modules instead of adding a second parser or data store. Keep `rust/pg-policy/src/line_policy.rs::check` and `port` for line authority. Read the base retired-path behavior in `rust/worker-core/src/retired.rs::regressions` and use its configured retirements as input without shadowing its generic predicate. Confirm the off-main test assertions against their real base and S1's installed gate adapter.

## Tests

- X01. E01, changed. cargo target python_ports::declared_retired_python_path_still_exists. Asserts B01's refusal even with a declared parity test.
- X02. E01, changed. cargo target python_ports::undeclared_same_public_name_requires_retirement. Asserts B01's refusal for an untouched same-capability module and accepts homonyms in unrelated namespaces, separate policies, and a real delegate.
- X03. E01, changed. cargo target capability_push::retirement_uses_the_same_range_in_hook_and_ci. Asserts B01's parity between CI and the installed push door on the same negative and positive commits.
- X04. E02, changed. cargo target python_ports::ported_rust_caller_matches_legacy_fixture_and_old_paths_are_absent. Asserts B02's success/output/errors, missing wiring refusal, still-present Python tests refusal, and canonical report without the old shadow TSV.
- X05. E01, changed. cargo target language_gate::authorized_python_shim_does_not_exempt_port_retirement. Asserts B01's one legal invocation plus deletions and no exemption arising from D-7250 alone.

## Non-goals

This gate does not rewrite legacy modules, implement the site-resume change, exercise arbitrary programs declared in catalog data, or infer parity from test existence alone.

## Acceptance

| ID | Entry | Result | Check |
| --- | --- | --- | --- |
| B01 | E01 | Both gate paths refuse declared or undeclared surviving implementations and leave unrelated public names usable. | X01 X02 X03 X05 |
| B02 | E02 | Port fixtures establish success and error parity through a Rust caller, and the one report accounts for historical rows. | X04 |

Run the card command, with the new or changed behavior demonstrated red against the starting base. Gate changes carry `Gate-Edit: D-7247`; an authorized Python call line or deletion carries `Python-Edit: D-7250` with the reason. Ports deleting obsolete Python tests record the required `Test-Removal` trailer and equivalent Rust coverage.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test python_ports --test language_gate && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test capability_push
```

Ship with: none (S1 owns the predecessor registry).
