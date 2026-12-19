# TRAIN-DEPLOYMENT-EVIDENCE-GO-ENFORCEMENT

- plan_source: Supplied Keeper digest for `plangraph:TRAIN-DEPLOYMENT-EVIDENCE-GO-ENFORCEMENT`; rule 3.35 replan, historical inventory 9df4c8c5c and rollout 862d7cc5, rule 3.124(5), D-7149, D-7207 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 4fdc66f080a0cdb8258cc466a201a7dc75e954b8c2fb65cb6358174284221117
- tree SHA-256: 4b79097ec505baebcedeaddff7ae4eaf121f90a9e898a8875f1d3a22b455ed57
- evidence_after_deploy: Compare a fresh authorized inventory page with Keeper evidence for one open and one closed item with landed runtime changes. Retain the pinned default refs, landing timestamps, target coverage and the closed item's unchanged epoch.

## Objective

Expose a read-only Keeper inventory of unresolved deployment evidence for default-branch landings, including completed items.

## Decision sources

- The Keeper digest restricts this replan slice to the landed-work inventory. The historical patch at `9df4c8c5c` and the proposal at `862d7cc5` describe completed-item coverage, each evidenced landing, revision-aware proof and refusal when a scan is incomplete. Treat those commits as design evidence, since they predate the current Rust snapshot. At this base `store_close.py::AUTO_STATES` and `_auto_merge_candidates` restrict normal close to open, claimed and in-review items. `store_close.py::_close_merged_auto_run` calls the close policy and collects its pending deployment output. An inventory must run independently of that close decision.
- Rule 3.124(5) and D-7149 removed the router GO gate. D-7267 owns PR admission via the merge queue. This slice reports data for an authorized deployment gate in a separate item. It cannot withhold a post-merge GO row or a close receipt. Provide UTC merge time and exact elapsed seconds for the consumer's historical older-than-24-hours rule. Report unknown age as null with an explicit reason and never mark unknown evidence complete.

## State and ownership

The Keeper database remains the owner of item state and submitted deploy evidence. The refresh owner pins registered project/default ref and publishes one generation of frozen Git facts. Use an inventory request with `inventory: true`, `apply: false`, project or all projects, the existing bounded cursor, and no watch or repositories-only mode. Require the existing router/system role before entering the inventory helper. The only Python change is a static Rust call at the existing authorized API dispatch boundary, passing the request and bounded snapshot input. Use D-7250 for that call. Read immutable item rows and evidence from the same store snapshot, including `done`, and take the landing evidence from the same frozen generation. Use a single read transaction or a generation check on every page. Repeated page reads are side-effect free. Missing rows, budget exhaustion, generation changes, unusable repository references or an incomplete refresh give typed refusal with a resume cursor where supported. No item state, evidence, audit or alert write occurs.

## Call paths

Use the authenticated `close_merged_auto` request in `api_routes.py::_close_merged_auto`; normal and watcher requests retain their behavior. Implement one Rust policy operation in the existing `keeper-policy` dispatcher. Consume bounded Keeper facts rather than materializing all done cards for every page. The adapter copies only item and evidence facts plus pinned snapshot facts, leaving grouping and policy in Rust. Use an explicit key-ordered cursor tied to project and snapshot generation. If a done item's target facts are absent from the active warm set, reuse `deploy_snapshot::Request` to gather them for the requested page outside the Keeper write lock on the same pinned refs, then recheck the generation. Report an incomplete page if that read cannot finish.

Group by canonical project, item and exact landing SHA. Use the default-ref merge timestamp rather than the tagged topic commit time when the commit was merged. Include direct default-ref delivery with no PR, alternate registered `Merge-Repo` delivery and `Plan-Item-Part` delivery even before the parent closes. Exclude abandoned topic commits and reverted or undelivered work under the existing index contract. Take target names from the existing deploy change classifier and historical host scope, remove targets only when a pinned tree proves they were retired, and match coverage to the specific landing and host/target. Ordinary doc-only changes have no runtime target. A `Live:` requirement still needs after-landing proof. Keep distinct landings distinct so a recent one cannot reset an old missing target. Emit ordered rows with item key, state, canonical repository, landing SHA, merge time, age, pending host/target pairs and reason, plus snapshot generation and completeness. At 24 hours exactly report that age without rounding, so a consumer can distinguish `>` from `>=`.

## Reuse

Use `context_sources.py::work_index` and its existing canonical Git and delivery indexes, `store_close.py::_snapshot_deploy` and `keeper_policy/deploy_snapshot.rs::Request::read_until` for pinned change topology, and the current deploy host/receipt policy at `keeper_policy.rs::Deployment::proof` and `evidence.py::deploy_missing`. Pass existing policy projections into Rust where they already exist. Extend the native snapshot schema additively and share the scan, without rebuilding Git, forge or evidence rules in the caller.

## Tests

- `inventory_reports_old_open_and_done_landings_without_closing` invokes the real authorized Keeper API from a Rust harness with local Git and fixture store. Assert exact landed timestamps and pending host/target pairs for open, done and part-only landings and no evidence, epoch, audit or state mutation. Reject a live-looking release that names the wrong ancestry.
- `inventory_uses_one_landing_identity_and_never_hides_incomplete_scans` exercises the Rust command and API with a PR-less direct commit, an alternate registration, an unrelated branch, a retired target, missing scan proof, duplicate citations and a subsequent new landing. Assert each qualified landing appears once and an unscanned or stale generation cannot certify clear.
- `inventory_paginates_the_pin_and_preserves_age_boundary` drives bounded API pages at an injected UTC clock. Cover 24 hours minus one second, exactly 24 hours, one second over, unavailable timestamps, stale cursor, unauthorized role and `apply:true`. Verify an ordinary auto-close dry-run keeps its existing response.

## Non-goals

The sibling tasks `TRAIN-DEPLOYMENT-EVIDENCE-CLI-REPORT` and `LE-PROBE-BUDGET-POST-LANDING-EVIDENCE` own the public report and live probe budget. `LE-ROUTER-GO-RUNS-DEPLOY-EVIDENCE-GATE` owns gate placement and consumption.

## Acceptance

The Rust integration target executes all three cases against the small fixture and the authorized live dry run matches its recorded pin. Confirm the reporting/gate integration is tracked under `LE-ROUTER-GO-RUNS-DEPLOY-EVIDENCE-GATE`. CLI report formatting, live probe budgeting and changing the merge queue or settlement authority are outside this slice.
