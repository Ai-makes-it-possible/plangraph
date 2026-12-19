# Move fleet gateway clients to central and retry restarts

plan_source: PLAN-pipeline-2026-12-17.v1.1.md, G6a and section 7
base commit: 1eaad4bb1ff9ed9d524e24729c76f12787fb6336
card SHA-256: ec66668740f0d7e966baacfc7c924913cc0880eefd23aa19003b284cca64ed11
tree SHA-256: 20444d8fc23915b444729b6300933500b48d875a3055fa5118265c183293cfde
evidence_after_deploy: Per-host route, child and management endpoint matches, upstream and approved export revisions, both central drift checks, rollback and resume receipts and scoped restart replay.

## Objective

Move every configured gateway client to the central upstream instance, retire the dead transports
from routing and recover review attempts across a gateway restart.

## Decision sources

- D-b selects the existing HTTPS edge from site network configuration. The route and launch
  admission reader resolves the parent process's `OMNIROUTE_BASE_URL`, then
  `PLANGRAPH_GATEWAY_URL`, then the host endpoint file, independently of the site mapping.
  `src/plangraph/routing_support/leg_state_flag.py:21-29` calls
  `quota_snapshots.py:385-398` without it. Supply the central URL through a winning parent
  environment value or the host file on every service and CLI host. A caller that passes a
  `gateway_url` mapping to `build_child_env` resolves that value after the two env values
  and before the host file (`clients.py:162-211,273-299`). The ordinary launch runner at
  `src/plangraph/spawner/runner.py:275` supplies no mapping. For the child, also check
  `OPENCODE_CONFIG_CONTENT`, the winning root overlay and the renderer's transitional override
  (`clients.py:218-247`, `opencode_overlay.py:120-159`, `opencode_render.py:171-185`).
  Verify the final child API path and the parent reader's actual `GET /api/providers`
  (`opencode_render.py:66-88`, `quota_snapshots.py:333-339`). Keep the endpoint and keys in site
  configuration. Report endpoint equality and configuration revision, with addresses and credentials
  redacted. Keep client authentication in the child and management authentication in the parent
  (`docs/opencode-gateway.md:67-72`).
- D-c disables native Muse CLI and direct Meta API transports. Use normalized exact
  harness/executable and provider/model identities, including `meta/`, `console-meta/` and
  registered aliases, such as the two default Meta rows (`src/plangraph/planner/legs.py:202-237`).
  OpenCode Go/Zen Muse remain eligible under their normal controls. Distinguish the OpenRouter
  vendor namespace from a direct Meta transport (`catalog/ai-registry.json:650-670,4394-4420`). G2a
  and RT-P0-OR-DRIFT precede G6a. Keep the plan order through G1, G2b, T2, G3, G4 and G6b.

## State and ownership

The attended operator owns a per-host receipt with the pre-cutover and effective endpoint and
policy revisions, winning overrides, child and route read-back, and rollback outcome. Capture
the rollback revision before applying. Dry run records planned changes only. On failure restore
both the parent reader and child endpoint settings for the affected host from its prior endpoint
revision. Keep the candidate exclusions and credential removal in force and leave completed hosts'
settings untouched. After an interruption the operator matches each receipt to the effective
revisions and fresh route and child read-back. Record the decision to skip a completed host with
matching evidence or restage the failed or unverified host. Re-read both hosts after rollback and
resume and retain the receipts and working workstation instance for G6b.

The operator binds the central drift playbook to the approved read-only export produced through
RT-P0-OR-DRIFT. Record its revision or content digest, export time, central deployment revision
and approval reference. Before any drift check, refuse a missing, unreadable, stale or
wrong-instance export. A current export has the approved digest and identifies the central
deployment and inventory revision being checked. If an approved apply changes the inventory,
obtain and approve a fresh read-only export through the same procedure for the post-apply check.
Keep the pre-apply receipt and both export bindings. The committed historical export
(`deploy/omniroute/live/server-combos.json:2-7,41`) still includes direct Spark.
`deploy/omniroute/combos.json:38-55` lists Spark as omitted.
`deploy/omniroute/apply.sh:536-537,570-584` reports a missing snapshot combo or an extra
registry combo, so the historical export and the rendered inventory cannot both pass.

Before either remote drift read on each host, the owner supplies a central manage-scoped
credential and the attended session provisions it in the site's dedicated CLI `DATA_DIR/.env`.
OmniRoute CLI reads `OMNIROUTE_API_KEY` from that regular mode-0600 file. Keep the value out of
the repository, arguments, logs, briefs and the spawner environment. Credential provisioning
and authentication configuration belong to the owner and attended session. The writer owns
the preflight and fixture coverage in the playbook and tests.

The retry owner and count belong to the admitted attempt lineage. The supervisor owns runs it
supervises, and the ordinary CLI owns its unsupervised seats. Use the same bounded schedule of 1, 2
and 4 seconds after a retryable failure (`rust/worker-core/src/review_run.rs:25-30`). Each retry has
a fresh attempt ID. On exhaustion use only the already admitted fallback when allowed, or retain the
last typed transport failure when pinned. Cancel and refusal release the normal reservation and
checkout. Dry runs consume no attempts. Reload follows the durable owner and latest attempt before
waiting, collecting or retrying.

## Call paths

The configured fleet uses the policy file selected by `PLANGRAPH_ROUTE_POLICY` or the packaged
default (`src/plangraph/planner/route_policy.py:169-191`). Pause `muse` for every role and add the
two direct Meta leg IDs to `review_tools_denied_legs` in the packaged and effective site policy.
`console-meta/` has only a review row on main. The `meta/` leg also has implement and research
roles, so the attended cutover must omit the Meta credential from the service environment and
per-host credential file visible to the run identity and omit it from the central apply keys
(`deploy/omniroute/apply.sh:290-309` may consider a provider with no remaining route legs).
The existing all-role `credential_skip_reason`
enforces that absence and `require_available` consults it for pins
(`src/plangraph/routing_support/liveness.py:43-50,72-87`, `host_keys.py:222-251`). Remove direct
Meta provider definitions and native Muse aliases from effective site client and launch inventories.
The native harness is already absent from main's built-in harness set (`legs.py:37-38`). `load_legs`
accepts a replacement JSON list, but the normal service route omits a legs argument
(`legs.py:509-534`, `src/plangraph/spawner/service.py:332-344`,
`src/plangraph/planner/routing.py:407-409`). A detached legs JSON file cannot implement the fleet
cutover. Check each deployed route and launch identity before accepting the host. A site override
must carry the same exclusions as the packaged policy. Use the existing service and scheduler
controls to drain or cancel queued dispatches that name either dead transport during the cutover.
Slice 2 supplies unconditional admission for injected credentials, explicit and stale inputs.

For the Rust port, eligibility returns admitted or a structured, nonempty disabled reason. Project a
permanent D-c reason onto normalized default and stale rows before candidate validation, ranking,
seat selection and skip serialization. Current installed rows and permanent policy outrank a saved
row's enabled state. Preserve the existing expiry comparison for temporary exclusions. Refuse an
unavailable or inconsistent binding before serializing a prompt or launching a child, including raw
explicit model/harness input, and revalidate the effective program/model after resolution and on
dequeue, resume and retry. The ordinary CLI and API must use the same Rust admission boundary. The
monitor can then refuse before its launch marker and release the ordinary permit
(`rust/worker-core/src/run/monitor.rs:85-121`).

## Reuse

- Use the existing registry renderer and paired removal of a dead route leg and its unavailable gate
  (`catalog/ai-registry.json:4311-4345`, `skills/routing-registry/SKILL.md`). Mark the retained
  direct `meta` and `meta_api` provider rows unavailable, without expiry, and leave the gated
  client-bound Zen entry in the Spark route. Render all consumers. A scratch render with the gated
  Meta leg removed and both providers marked unavailable matched the committed OmniRoute, LiteLLM,
  IDE and OpenHands surfaces. Regenerate the Spark row in
  `deploy/omniroute/clients/models.md:91`, the target selected by
  `tools/registry.py:195,4287-4307,4413`. Update the accompanying route and direct Meta
  guidance (`clients/models.md:118-124,352-360,430-435,513`) to say that the direct leg is
  disabled, the Zen leg is client-bound to OpenCode, and the Spark combo remains omitted.
  Keep the existing separate OpenRouter policy. Record the dated reason in the registry and
  deployment ledger. Reuse `deploy/omniroute/apply.sh:38-49,511-537` for dry run
  and read-only drift against both the snapshot and the registry. Apply only through the existing GO
  path. Carry forward the host-client key documentation relevant to this rollout from attended
  commit `6376eec1a` with provenance.
- Reuse the Rust spawner's adapter transport, exact reference handling, plan and native launch entry
  points (`rust/pg-spawnd/src/adapter.rs:44-82`, `leg_ref.rs:31-73,237-265`, `placement.rs:166-206`,
  `launch.rs:209-242`). The catalog adapter's current projection omits harness, disable reason and
  expiry, so obtain those from the ported leg facts before selection. Preserve the accepted G2a slot
  rule and the existing rank, risk, benchmark and seat policy contracts. Keep harness formatting,
  credential rendering and other unaffected adapter operations on their existing paths.
- Reuse `rust/worker-core/src/outcome/markers.rs:88-105,117-140` for harness/provider diagnostics
  and `review_run.rs:12-30` for existing reset detection and schedule. Classify exact HTTP 503 from
  the attempt's error event or shaped stderr diagnostic and the admitted gateway transport, with no
  terminal review answer. A generic ProviderUnavailable marker and review text are insufficient.
  Preserve quota, auth and terminal verdict precedence.

## Slices

Land each slice as its own reviewed repair under R1, with two distinct served non-writer families
and full CI on the exact candidate. Keep the bootstrap G2a in its own PR under its 12-file and
400-line limits, with its slot-only change and existing witness rules. Measure the committed diff
with `checkpoint-size BASE HEAD` before assigning seats. Main admits at most 25 files and strictly
fewer than 100,000 patch bytes (`rust/pg-hook/src/checkpoint_size.rs:5-6,26-27,70-78`). The original
24-file budget omitted the actual Rust ports, scoped reattachment and CLI lineage owner. Those paths
make the complete fix too large for this second repair PR. The card and tree authorize slice 1 only.
Before dispatching each subsequent slice, record its exact file list, added plus deleted line budget
and check in its own card and tree. Serialize shared routing, retry and `.docs-map` changes in plan
order.

### Checkpoints at the current base

Slice 1 landed in PR #1441, recorded under D-7262
(`plangraph-data:router/docs/decisions-log.md:7030`). The checkpoint specs
below were prepared at `c4fac016f53388403c4d5daf184d54ef59524558`.
The parent card still describes the reviewed slice 1 artifact.

- [Rust planner](OR-REGISTRY-RECONCILE-RUST-PLANNER.md) covers slice 2 candidate
  projection and route parity on default, installed and restored rows.
- [Rust dispatch](OR-REGISTRY-RECONCILE-RUST-DISPATCH.md) follows the planner.
  Confirm its replacement door and Python deletion inventory at the planner
  head before authorizing the implementation checkpoint.
- [Supervisor restart](OR-REGISTRY-RECONCILE-SUPERVISOR-RESTART.md) follows
  dispatch and owns slice 3. Keep its part attachment, identity and retry
  budgets unchanged by the later CLI-owned slice.

1. **Fleet cutover and configured route exclusions.** Land the default policy, registry removal,
   models guide, central drift playbook and Rust fixtures together. The removed declaration and
   its gate land atomically with the new absence assertion and the deletion-only migration of
   coupled tests. Delete `MetaApiProviderTests.test_the_leg_is_declared_only_where_it_is_gated`
   (`tests/omniroute/test_registry.py:2161-2174`). In `test_registry_render.py` delete
   `test_the_legged_paid_route_is_rendered`, the IDE extra-surface case, and the five render
   expiry cases and their shared `with_untils` helper (lines 500-530,693-710,1708-1751).
   Keep the independent `test_leg_is_unavailable_ignores_the_until_field` test.
   The Rust tests drive the same renderers through their existing CLI. This port adds two
   deletion-only Python paths and one Rust test path. The slice budgets **13 files and 1,063
   added plus deleted lines**. If the measured diff reaches 100,000 bytes or exceeds 25 files,
   first land a reviewed Rust migration of the five expiry cases using the surviving Zen gate
   with those Python deletions. The cutover then lands the registry and its new absence assertion
   with the remaining coupled test migrations. In the attended deployment update the effective
   site policy and every configured host's child and management settings. Require clean per-host
   read-back and both central drift checks. Site settings and deployment receipts are operator-owned.
2. **Rust route and launch admission.** Port the data-bearing boundaries in ordered checkpoints.
   First move candidate eligibility and reason projection into Rust before ranking and seat
   selection. Drive the default catalog, site rows and stale entries through it. Use the existing
   planner input validation and provider selection contracts and produce a single eligible ordered
   plan for CLI and API. In the first checkpoint exercise the new planner on Rust parity fixtures
   while the configured fleet continues using slice 1. Then switch the ordinary CLI/API route and
   spawn doors, including the `SpawnService._spawn_seats` path at `service.py:548-553`, to the same
   Rust admission and dispatch. Preserve ordinary CLI ownership for seats without a supervisor
   finish hook. Delete the superseded Python eligibility, skip construction,
   route and launch dispatch only when their callers have moved. The deletion inventory begins at
   `src/plangraph/planner/legs.py::leg_active`, `planner/routing.py::route_card` and `plan_spawn`,
   `spawner/service.py::_route` and `_spawn`, `spawner/target.py::admit_leg` and
   `runner.py::SpawnerRunner.spawn`. Follow their remaining call sites, including probe, overflow,
   the Python CLI `route` and `spawn` and the launch adapter. Preserve unrelated resolver functions.
   Route the Rust CLI's ordinary seats and the API to the common Rust planner and launcher. Guard
   the concrete launch in `LaunchAdapter::request`, `runs.rs::start_prepared`,
   `review_retry.rs::prepare` and the direct retry `RunSpec`, then guard again in `run/monitor.rs`.
   Both checkpoints count the Rust additions, superseded Python deletions and parity tests. The port
   replaces the original six-line Python bridge budget and requires fresh sizing of both checkpoints
   before review. Include `rust/worker-core/src/routing_policy.rs` and its module registration,
   `rust/pg-spawnd/src/placement.rs` and its adapter/caller changes,
   `rust/plangraph-cli/src/review.rs`, the affected Python deletion inventory, and mapped
   `docs/routing.md` and `docs/SPAWNER.md` in the later cards as applicable. Run `cargo test
   --manifest-path rust/Cargo.toml -p pg-spawnd --test gateway_transport_admission` through the
   candidate CLI/API doors after the switch.
3. **Supervisor restart recovery with exact split input.** Move the scoped reattachment needed by G4
   into this slice. `runs.rs:223-224,304-311` attaches a `PartDispatch` on initial launch but gives
   the generic retry hook no group. `review_retry.rs:104-110,388-398` can still retry a pinned seat.
   Carry an owned, manifest-bound part into its finish hook. Reuse `review_part_launch.rs:26-67` for
   pinned preparation and `review_part_scope.rs:26-44,296-349` for reattachment after isolation,
   including the inline and isolated-file carriers. Bind the original group, part index, manifest
   and patch digests, pinned base and head and brief digest to the run. Keep the original
   patch/brief bytes under the existing private dispatch ownership and rederive and verify them from
   the pinned input on reload. Refuse without launch if the scope or bytes are missing or changed.
   Save the retry count and new attempt identity in the existing run record before returning a retry
   `RunSpec`, using the save and rollback sequence at `review_retry.rs:480-555`. Maintain the
   existing part replacement ceiling (`review_part_executor.rs:155-174`) and count same-run retries
   inside the transport budget. On recovery of a persisted unfinished dispatch, the part executor
   reconciles the recorded run and the retry's own launch marker before proceeding. Publish the
   supervisor owner before first dispatch and record exhaustion against that same-leg budget so the
   CLI can collect the terminal outcome. This checkpoint owns `runs.rs`,
   `review_retry.rs`, the part launch, scope and executor paths and their state/readers, shared
   marker and retry classification, the supervisor Rust fixture, `.docs-map`, changelog and
   `docs/SPAWNER.md` and `docs/REVIEW-METHOD.md`. Check with `cargo test --manifest-path
   rust/Cargo.toml -p pg-spawnd --test central_gateway_restart`.
4. **Ordinary CLI restart recovery across run IDs.** Use `rust/plangraph-cli/src/review.rs:625-666`
   as the owner of the saved dispatch context and make `review_fallback.rs::recover` take that
   context. Extend the existing seat completion and attempt records, with a durable root keyed by
   the original dispatch identity and slot. Bind repo, base, head, scope, brief digest and leg,
   parent and successor IDs, owner, spent count and due time to the same lineage. Under a
   per-lineage lock atomically save the successor ID and charged retry before respawn, then use that
   ID at the Rust dispatch boundary. Reload or concurrent collection resolves the saved successor
   and never opens a second retry series. For an intent with no launch marker, resume only the
   recorded attempt identity. For a launched or uncertain child, read the authoritative run before
   deciding, and refuse a conflicting binding. Keep ownership on the supervisor after it spends its
   budget. `review_outcome.rs:135-148` currently counts only the current run's attempts. Replace
   that projection for the new restart class with lineage read-back. Follow it in ordinary
   collection and deferred `--finish-seat` (`review.rs:436-441`, `review_seat_completion.rs:21-79`).
   Older completed records still collect normally. Older failed records without a proven current
   lineage cannot reopen a restart budget. This checkpoint owns those four CLI modules, the lineage
   helper and only the Rust dispatch handoff needed for the preassigned ID, the CLI Rust fixture,
   `.docs-map`, changelog and `docs/REVIEW-METHOD.md` (mapped at `.docs-map:232`). Check with `cargo
   test --manifest-path rust/Cargo.toml -p plangraph-cli --test central_gateway_restart`.

The freeze allows zero added Python lines in these slices.
`rust/pg-policy/src/line_policy.rs:79-90,100-124,137-151` allows one literal subprocess call in a
net-deleting port commit with trailer `Python-Edit: port routing-policy` if a literal invocation can
carry the contract. The proposed dynamic calls fail that rule. `legs.py:391-394` needs a leg and
time and returns a bool. `rust/plangraph-cli/src/routing_policy.rs:85-105` consumes stdin and
returns JSON. Call the Rust resolver directly from the ported callers. Delete replaced Python
implementations and preserve existing named regressions until Rust replacements cover the same entry
points.

## Tests

- Slice 1 `central_route_every_host` runs `python -m plangraph.spawner.cli route` and
  `launch-spec` in fresh subprocesses (`src/plangraph/spawner/cli.py:388-390,440-444`).
  Use the correct site `gateway_url` materialized as the child's explicit provider setting and
  two isolated loopback listeners. Bind `PLANGRAPH_BIN` to the candidate CLI for the route
  reader's policy calls (`src/plangraph/routing_support/leg_state.py:736-741`). Use a fixture
  discovery result with an eligible gateway leg so a local fallback cannot satisfy the read.
  With both parent env overrides unset, point the parent file
  at the stale listener. Assert the child setting resolves to the central listener and observe
  the route reader's actual authenticated `GET /api/providers` at the stale listener
  (`quota_snapshots.py:333-339`). Return HTTP 503 there and valid provider state from the
  central listener.
  Correct the host file, launch a fresh process to avoid the cached reader, and require a successful
  new central read with no request to the stale listener. Repeat the stale override control with
  an otherwise correct file, and the explicit stale child URL control with a correct parent.
  Assert the client credential never goes to the management listener and the parent-only management
  token is absent from the returned launch environment. After deployment repeat read-only on every
  configured host and require zero `OmniRouteUnreachable`.
- Slice 1 `configured_routes_skip_dead_legs` drives the effective site policy through fixture
  routes for review, implement, research and orchestrate. Use D-c's credential-free Meta
  configuration and make the fixture discovery report both default Meta spellings. Assert the
  review deny for both IDs, the missing-key skip on the other roles where the Meta row appears,
  the native Muse pause in the effective policy and an eligible OpenCode Go route. Assert the
  registry contains no direct Meta route leg, including a gated entry. Run the fixture against the
  main policy and registry to observe the old route and policy state.
  `central_rollout_restart_resumes_by_host` uses two independent host file, environment and
  spawner-state fixtures and the candidate `PLANGRAPH_ROUTE_POLICY` in both. Use the old policy
  as the negative control for the two review denials. After a dry-run launch and successful
  cutover read-back on the first host, fail the second host's management read and restore only
  its parent and child endpoint configuration while its old endpoint is still available.
  Re-run the actual route and dry-run launch-spec commands for both hosts. Assert that the
  second host uses the restored endpoint and retains the Meta and native Muse exclusions and
  OpenCode Go eligibility. Check both direct Meta launch pins refuse with no launch payload.
  Assert identical saved settings and effective endpoint, route and launch policy on the first
  host across the second host's rollback and restaging. Use fresh route and child read-back in
  the attended rehearsal and require the operator's recorded skip/restage decisions and evidence
  for each host before G6b.
- Slice 1 `central_drift_refuses_missing_management_file` runs the README preflight for both
  drift modes. Assert stderr names the absent file, the command exits 2 and the fixture receives
  no request. Apply the same check to comment-only values and quoted blank values with trailing
  comments. `central_drift_reads_with_management_file` runs that same playbook block through
  both real `apply.sh` drift commands with an OmniRoute CLI stand-in first on PATH. Have the
  stand-in accept only `--output json --no-color combo list` and send the generated bearer from
  the private fixture directory's mode-0600 `.env`. Clear inherited auth. Serve loopback health and an
  authorized combo list matching both the scratch approved export and the rendered registry.
  Assert each `GET /api/combos` carries the fixture bearer and both reads exit 0. Return 401 for a
  different bearer and assert exit 3. Assert the fixture value is absent from arguments and captured
  output. Run the exact README command block from the Rust fixture so the refusal and the reads
  exercise the attended entry point.
- Slice 1 `direct_spark_stays_omitted` reads the real registry and renders through
  `tools/registry.py`. Assert both direct Meta providers remain declared and unavailable without
  expiry, no route lists a direct Meta leg or its gate, the paid orchestrator stays legless,
  Spark stays in the OmniRoute omitted list and out of the IDE and OpenHands output, the Zen
  gate remains in the generated guide, and the separate OpenRouter exclusion remains in force.
  `registry_renders_ignore_expiry` compares CLI render bytes for OmniRoute, LiteLLM, IDE,
  OpenHands and models-doc. In scratch copies vary each of `cxa`, the Spark Zen gate, the
  `l2-worker` first serving leg with an expiry-only entry, and the `agy` client across
  absent, past and future expiry, preserving permanent flags. The scratch fixtures use
  `--registry` and `--config` (`tools/registry.py:4336-4414`).
  `render_preserves_paid_markers_and_ide_surface` replays the LiteLLM managed-marker
  creation, leg-removal and credential-reference checks and the IDE extra-surface case.
  Use separate scratch registries for the positive controls. In the LiteLLM copy, enable
  the retained provider and add its leg only to `l1-orchestrator-paid`, with the managed marker
  pair supplied in the scratch config. Render with and without that leg as in the original case.
  In the IDE copy, enable the retained provider and add its ungated leg only to Spark. Add an
  unrelated `surfaces.openhands.direct_profile` entry to that input, and assert the rendered
  Spark row still lists exactly the OmniRoute surface and its OpenCode and OpenHands clients
  (`tools/registry.py:1806-1810,1856-1861`).
- Slice 2 `disabled_transports_never_dispatch` drives ordinary CLI and API route and spawn with
  credentials present, and covers the default catalog, installed site rows, raw pins, a stale
  enabled snapshot, queue/resume, same-leg and alternate retries. Assert successful default routing
  with both nonempty Meta skips (`legs.py:106,222-237`, `routing.py:627-629`), a native Muse
  refusal, eligible OpenCode Go and no payload or child launch for the refused transports. Check a
  temporary disable before expiry and at expiry and a permanent block after both times.
- Slices 3 and 4 `central_restart_during_run` drive the candidate supervisor finish hook and
  ordinary CLI recovery, including a CLI collecting a supervisor-owned run. The fixture edge answers
  the first model call, returns HTTP 503 on a subsequent request of that same active run and
  recovers. Drive the main harness error parser with the actual response diagnostic and include
  review prose mentioning 503 as a negative control. Compare actual scoped patch and brief bytes
  from both carriers before and after the 503, including exactly the same part with other files in
  the overall diff. Assert one counted result, exact 1/2/4 schedule under persistent 503, no extra
  CLI series after supervisor exhaustion, and unchanged auth, quota, terminal verdict and reset-only
  handling. Reload a CLI-owned lineage with two retries spent and simulate a crash between saving
  the successor and observing its launch. Assert a single remaining retry and one collection even
  when a second collector races the first.

## Non-goals

Workstation shutdown belongs to G6b. Direct-transport changes and witnessing belong to G1. G6a
leaves seat quorum, family rules, provider credentials and the upstream build policy under their
existing owners.

## Acceptance

Slice 1 card check runs both Rust fixtures, validates and re-renders the registry consumers in check
mode, runs the combo contract and runs the existing apply dry run with
`AUTOOS_OMNIROUTE_URL` set to the closed loopback used in
`tests/omniroute/_apply_node_sandbox.sh:288`. The wrapper overrides `OMNIROUTE_BASE_URL`
(`deploy/omniroute/apply.sh:73-79`). Use `rust/test_support/python.rs::command` in Rust fixtures
to drive the existing Python CLI entry points. In the attended playbook set
`AUTOOS_OMNIROUTE_URL` to the central management base for both reads. The URL override skips
Docker's `manage.key` lookup, and the machine token is loopback-only
(`deploy/omniroute/apply.sh:375-401`). Put both reads behind one README command block that
sets the site-configured CLI `DATA_DIR` for the drift commands and clears any inherited
`OMNIROUTE_API_KEY` in that invocation. Use an attended CLI profile with no active credential
context and a single nonempty `OMNIROUTE_API_KEY` entry in its `.env`. The
CLI's `.env` banner is already stripped by `omni_json` (`apply.sh:406-414`,
`tests/omniroute/_apply_node_sandbox.sh:69-71`). Before contacting the gateway, refuse a missing,
unreadable, empty or incorrectly permissioned file, name its resolved path on stderr and exit 2.
Drift exits 1. An unreadable or HTTP 401 live response still exits 3 (`apply.sh:469-473,529-534,584-589`).
Keep the parent route reader on its separate `PLANGRAPH_GATEWAY_LOG_TOKEN` or
`PLANGRAPH_GATEWAY_LOG_TOKEN_FILE` setting (`src/plangraph/routing_support/opencode_render.py:261-270`).
Explicitly set `AUTOOS_DRIFT_SNAPSHOT` to the validated approved central export for `apply.sh --drift`.
Run `apply.sh --drift --drift-against registry` against the rendered inventory on the same
endpoint and require exit zero from both after deployment. Record both read-backs bound to the
candidate, upstream and export revisions and the fleet endpoint, rollback and resume receipts.

For the later restart fixtures, build the candidate CLI before the supervisor test. Use Cargo's
executable for the tested package, with verified archive output where supplied
(`rust/test_support/python.rs::cargo_binary`, `rust/pg-spawnd/tests/common/binary.rs:9-32`). Bind
`PLANGRAPH_BIN` to that CLI. When running the CLI test, install the candidate supervisor as
`pg-spawnd` in a test-private PATH prefix and assert resolution before dispatch. The CLI package
does not build it and the split client uses PATH (`rust/plangraph-cli/Cargo.toml:9-46`,
`rust/worker-core/src/review_part_client.rs:60-66`). Exercise both candidates with default dispatch
and fail on an unrelated checkout or installed binary. Apply this binding to later G1, G2b, G3, G4
and T2 process-boundary checks. The full G6a done criteria, including the restart replay, apply
before closing G6a and advancing to its dependants.
