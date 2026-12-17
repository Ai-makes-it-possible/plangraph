# PYTHON-REMOVED-AFTER-EVERY-RUST-PORT

plan_source: PLAN-pipeline-2026-12-17.v1.1.md S2 through line 496 (SHA-256 5b0bc341072b9a73a99c78abcc37daceb8aa27beb9012dcd6d4b89cc8369ce4d)
base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430
card SHA-256: 486743964c62fcf204544312653bff47df397ca070be603a8608ec4ce4f66049
tree SHA-256: 1274e6b258d9e7529d92b387ca9d6072baed3382e16ec03aa2cedf793106e664
evidence_after_deploy: Attach committed port-retirement replay results for both installed hook and required CI, with old and Rust caller parity summaries and the unresolved historical inventory.

## Objective

Require a Rust port to retire its Python twin and preserve behavior through the Rust caller in the same change.

## Decision sources

- Start stacked on the pushed S1 (`DUP-GATES`) head when unlanded, under D-7251. The recorded main commit is the evidence floor. The dispatcher records the actual predecessor SHA and revalidates the delta after a move. Once S1 is landed and deployed, start from green main carrying that schema. Keep the common `PIPELINE-REVIEW-SLOT-BOOTSTRAP` prerequisite for dispatch. Plan §3.5 S2, §7, MAP2 §§1–2 and review r1 B13 govern scope. S1 produces the committed catalog, the B9C seed debt and protected CI/hook command. S2 installs a new retirement mode under the same activation protocol.
- For a full port, bind the S1 capability ID, matching public identity, Python source and old test nodes, Rust owner, actual Rust caller, caller parity targets and paths retired in the committed change. Keep the existing `Ported-From` and `Ported-Test` trailers as corroborating paths and compare them to the registry delta. The existing `Python-Edit: port <capability>` grammar remains a language-gate input, while phase-one Python edits use `Python-Edit: D-7250` with a reason. Infer deleted Python paths as retirement candidates only when the commit/registry binds them to the replacement or existing port authority. An incremental adapter has distinct identity, surviving callers and incomplete status. Authorization for deletion or an adapter does not establish a completed port.
- Use qualified command, console or MCP identity first. For symbols match qualified same public name inside the registered capability boundary using S1 parser facts and the base/head export or caller change. Refuse an undeclared live Python twin when a Rust replacement claims that identity, including an untouched Python file inherited from main. Do not treat unrelated public names from different namespaces, imports, and true delegating adapters as twins. For declared-retired paths use committed file existence even if Git classified the change as a rename. Resolve imports, config, command registration and path references to their actual destinations. Reject residual references to removed implementations and tests, stale caller exemptions and absent Rust parity definitions.
- MAP2 lists `a1f1c5c15`, `b6efe86ca` and `00d30241a`. Cherry-pick their policy and fixture changes into the card scope, resolving against S1. Reconcile the crate-owned TSV from `b6efe86ca:rust/pg-policy/python-port-inventory.tsv` and the S1 seed as migration inputs, including the inventory's still-live caller cases. Record whether each old row is proven retired, remains debt, or expects an owning port. Keep one durable catalog and expose its rows through the report. Leave the unrelated site-resume functionality from the first cherry-pick with its owner.

## State and ownership

The protected base owns authority and pre-existing debt. Git supplies per-commit trailers and code, including merge conflict edits, and the final delivered tree supplies retirement and caller evidence. Evaluate the reviewed PR as a whole. Preserve S1's protected debt only for the same identity, qualified definitions and permitted callers, and allow it to shrink. Disallow the same surviving Python module as a newly declared port, even when the candidate carries an empty test of the right name. `a9d90785f:rust/pg-policy/tests/capabilities_gate.rs:232–267` is the imported expectation to split. Gate findings and reporting use the same validated facts.

The protected retirement activation binds the installed checker revision, test runner and trust configuration. Use the same first-candidate verification and protected-base switch as S1. Standalone language checks preserve registry-free behavior before activation, following the protected-base installation precedent in `rust/pg-policy/src/line_policy.rs:166–168`. After activation the protected base or the independently pinned exact bootstrap decides that retirement is mandatory. Missing or corrupt base or head catalog, missing proof for a new port, or a head deleting activation refuses even if a stale worker offers a pre-install checker. The generic retired-pattern validator retains its previous behavior and fixture controls.

Newly completed ports require caller parity evidence v1. A protected CI job and the installed trusted hook runner share one Rust producer and checker. The producer uses the protected release's exact test executor, and accepts an exact tuple of package, Cargo target, fully qualified test, registered Rust caller, reviewed fixture digest and required old-success/error control IDs. The protected reviewer approves the test/fixture mapping for a new port in the exact-head input independently of candidate claims. The runner explicitly selects the test irrespective of affected-path CI selection (`rust/plangraph-cli/src/fast_check_selector.rs:123–126`) and observes actual test execution, exact count and exit/wire assertions. Exercise the protected fixture against the legacy base behavior and committed head caller; include a wrong-output/error mutation control so a named empty body cannot satisfy the oracle. Use candidate code in an isolated checkout with no access to the runner's signing or output authority. The proof envelope binds project, base/head Git SHA, policy and runner digests, capability/public identity, caller path and entry identity, exact test tuple, fixture digest, observed control results, executed/passed counts and final status. Produce it in protected CI for required checks or locally from the trusted installed runner before the hook guard returns. Local evidence need not wait for CI after push. Pass proof through a protected runner-owned channel or verify the protected producer's signature using installed/base-pinned trust. Never accept candidate stdout, a filesystem marker, a general green receipt or a file containing an arbitrary test (`a9d90785f:rust/pg-policy/src/capabilities_map.rs:162–169`). Capture actual results, proofs and report output atomically, read-only on Git. Missing, stale, skipped, empty, failing or replayed-for-another-caller evidence refuses. Export only verdict and digest summaries outside the supplied bundle.

## Call paths

- E01. Run the same validator in S1's required CI and trusted installed pre-push command, before the lane shortcut. Extend the S1 workflow and installed Rust push adapter to acquire and pass the parity result from the approved producer (candidate files are inputs). Preserve standalone language-freeze in `rust/pg-policy/src/main.rs::run` and authorization in `line_policy.rs::python_authorized`. Standalone language checks share the one retirement evaluator, using the protected installation boundary. Retry recomputes or verifies proof for the exact range.
- E02. The report and caller parity use the same registered owner and caller. The representative Rust caller fixture launches the command that actually owns the public identity, verifies old and Rust output and errors, and probes the obsolete path and caller wiring directly. CI and the installed runner invoke the same exact test executor and provide its typed output to the retirement evaluator. Report replay has no ability to grant a pass or publish a receipt.

## Reuse

Adapt `00d30241a:rust/pg-policy/src/python_ports.rs::check`, `check_port`, `references` and `report`; use S1's schema, committed tree, and syntax modules instead of adding a second parser or data store. Keep `rust/pg-policy/src/line_policy.rs::check` and `port` for line authority. Read the base retired-path behavior in `rust/worker-core/src/retired.rs::regressions` and use its configured retirements as input without shadowing its generic predicate. Confirm the off-main test assertions against their real base and S1's installed gate adapter.

## Tests

- X01. E01, changed. cargo target python_ports::declared_retired_python_path_still_exists. Asserts B01's refusal even with a declared parity test.
- X02. E01, changed. cargo target python_ports::undeclared_same_public_name_requires_retirement. Asserts B01's refusal for an untouched same-capability module and accepts homonyms in unrelated namespaces, separate policies, and a real delegate.
- X03. E01, changed. cargo target capability_push::retirement_uses_the_same_range_in_hook_and_ci. Asserts B01's parity between CI and the installed push door on the same negative and positive commits.
- X04. E02, changed. cargo target python_ports::ported_rust_caller_matches_legacy_fixture_and_old_paths_are_absent. Asserts B02's success/output/errors, missing wiring refusal, still-present Python tests refusal, and canonical report without the old shadow TSV.
- X05. E01, changed. cargo target language_gate::authorized_python_shim_does_not_exempt_port_retirement. Assert the one legal invocation plus deletions and no exemption arising from D-7250 alone.
- X06. E01, changed. cargo target capabilities_gate::protected_twin_debt_is_distinct_from_a_new_port. Keep the protected historical control and reject a new same-name declaration and empty parity test.
- X07. E01, changed. cargo target language_gate::retirement_activates_only_on_a_protected_install and retired_patterns::registry_free_legacy_retirement_still_checks_configured_paths. Prove pre-install registry-free success, the existing independent retired-pattern refusal, then post-install refusal for catalog loss or corrupt schema on the same fixtures.
- X08. E02, new. cargo target python_ports::caller_parity_requires_exact_executed_trusted_evidence and ci_workflow_rules::port_parity_is_required_even_when_affected_selector_omits_it. Exercise the protected producer and both consumers against executed success and skipped, zero-test, stale head/fixture/caller, failed and candidate-authored proof. Assert the protected runner tests the exact caller despite a path-selector skip, and its mutation control detects an empty assertion.

## Non-goals

This gate does not rewrite legacy modules, implement the site-resume change, exercise arbitrary programs declared in catalog data, or infer parity from test existence alone.

## Acceptance

| ID | Entry | Result | Check |
| --- | --- | --- | --- |
| B01 | E01 | Both gate paths refuse post-install catalog loss or a surviving new twin, and preserve protected debt and pre-install language checks. | X01 X02 X03 X05 X06 X07 |
| B02 | E02 | Executed, head-bound caller fixtures establish parity and the report accounts for historical rows. | X04 X08 |

Run the card command, with the new or changed behavior demonstrated red against the starting base. Gate changes carry `Gate-Edit: D-7247`; an authorized Python call line or deletion carries `Python-Edit: D-7250` with the reason. Ports deleting obsolete Python tests record the required `Test-Removal` trailer and equivalent Rust coverage.

```sh
cargo test --locked --manifest-path rust/Cargo.toml -p pg-policy --test python_ports --test language_gate --test retired_patterns --test capabilities_gate && cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test capability_push --test ci_workflow_rules
```

Ship with: none (S1 owns the predecessor registry).
