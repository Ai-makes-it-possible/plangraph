# TRAIN-DEPLOYMENT-EVIDENCE-GO-ENFORCEMENT

- plan_source: Supplied Keeper digest for `plangraph:TRAIN-DEPLOYMENT-EVIDENCE-GO-ENFORCEMENT`; rule 3.35 replan, historical inventory 9df4c8c5c and rollout 862d7cc5, rule 3.124(5), D-7149, D-7207 and D-7267.
- base commit: `e75569ca387213a86155c6c1a8727b4f225d4b9a`
- card SHA-256: 7ed4423be7dbb693beec7e1bb28d3a1d4a275b39c5d41752f06f3e25b0a8da48
- tree SHA-256: a354fbe15012e63202bf3fbd3e6477dc8838316ccd7152e4cf60ddee0dcc4955
- evidence_after_deploy: Compare a fresh authorized inventory page with Keeper evidence for one open and one closed item with landed runtime changes. Retain the pinned default refs, landing timestamps, target coverage and the closed item's unchanged epoch.

## Objective

Expose a read-only Keeper inventory of unresolved deployment evidence for default-branch landings, including completed items.

## Decision sources

- The Keeper digest restricts this replan slice to the landed-work inventory. The historical patch at `9df4c8c5c` and the proposal at `862d7cc5` describe completed-item coverage, each evidenced landing, revision-aware proof and refusal when a scan is incomplete. Treat those commits as design evidence, since they predate the current Rust snapshot. At this base `store_close.py::AUTO_STATES` and `_auto_merge_candidates` restrict normal close to open, claimed and in-review items. `store_close.py::_close_merged_auto_run` calls the close policy and collects its pending deployment output. An inventory must run independently of that close decision.
- Rule 3.124(5) and D-7149 removed the router GO gate. D-7267 owns PR admission via the merge queue. This slice reports data for an authorized deployment gate in a separate item. It cannot withhold a post-merge GO row or a close receipt. Provide UTC merge time and exact elapsed seconds for the consumer's historical older-than-24-hours rule. Report unknown age as null with an explicit reason and never mark unknown evidence complete.
- The card declares `REPLAN-B133-HYDROGEN-FINDINGS` as a serial prerequisite. That checkpoint owns the first edits to `keeper_policy.rs`, `docs/keeper-operations.md`, `capabilities.toml` and the shared bridge grammar. Re-anchor this card on its accepted main commit before implementing the inventory command and its own port declaration.

## State and ownership

Use `inventory: true`, `apply: false`, a project or all projects and the existing bounded `limit`/`after` shape. Reject watch and repositories-only mode. The database owns item and submitted evidence state. `api.py::KeeperHandler._write` consumes the current refresh before the route. `api_routes.py::MergeRefresh` owns the bundle and transient `_generation`. That number is not a published store field. Construct the inventory pin from `store._item_cache_gen()` and the sorted published repository tuples `(project, ref, target, verified_at)` in `store.__dict__["_warmed"]`. Include `_merge_scan_errors` in the completeness decision. Recompute the pin on every page and refuse a cursor when it differs. Use one committed read snapshot for the item and evidence rows. The result is read-only.

## Call paths

Add one D-7250 call line in `api_routes.py::_close_merged_auto` for the inventory request. That line invokes the exact `keeper-policy deployment-inventory facts` envelope approved in the prerequisite and includes the existing `store._require_role(principal, "system", "router")` authorization before any row read. For its payload use these base store interfaces.

| Fact | Exact source |
| --- | --- |
| Candidate page | Use `store.conn.execute` with the static key-ordered item SELECT shape from `store_close.py::_auto_merge_candidates` and parameterized project/cursor. Include `done` alongside `AUTO_STATES`, exclude goals and operator tasks, and bound the read to `limit + 1` with the existing 100 maximum. Calling `_auto_merge_candidates` itself would omit completed cards. Hydrate selected rows with `store_support.py::_hydrate`. |
| Evidence and merge scope | For selected keys use `store_support.py::_evidence(key)` and `store_close.py::_merge_repository(item)`. Pass normalized evidence, item metadata and merge repository hint. Avoid `_all_items` and `_evidence_by_key`, which materialize the whole store. |
| Frozen Git facts | From `_warmed[project]` pass the pin and only candidate-key delivery summaries from `context_sources.indexed_work` and `indexed_parts`. Include `_named_landings` and the candidate `_deploy_warm[(project,key)]` when present. Pass project-scoped `_release_project` and `_release_coverage` plus `_merge_scan_errors`. A missing or stale pin causes an incomplete result. |

In the HTTP request lock the Rust `facts` operation validates the bounded payload and returns a page of inputs and a pin. It performs no Git/forge I/O. Keep the allowed Python handoff to that return line. The native Keeper inventory consumer invokes this authenticated read, resolves authorized repository registrations on the Keeper host and executes `keeper-policy deployment-inventory report` against the pinned commits outside the request lock. When a completed item has no active warm deployment entry, the report extends the native snapshot for that item using the same pinned repository SHA. It revalidates the page pin with the facts operation before certifying completeness. Malformed inputs, elapsed deadlines, stale cursors and missing object data report `complete=false` with a reason. The authorized gate consumer treats those as unavailable evidence. The standard close and watcher requests continue through the existing code.

Group by canonical project, item and exact landing SHA. Use the default-ref merge timestamp rather than the tagged topic commit time when the commit was merged. Include direct default-ref delivery with no PR, alternate registered `Merge-Repo` delivery and `Plan-Item-Part` delivery even before the parent closes. Exclude abandoned topic commits and reverted or undelivered work under the existing index contract. Take target names from the existing deploy change classifier and historical host scope, remove targets only when a pinned tree proves they were retired, and match coverage to the specific landing and host/target. Ordinary doc-only changes have no runtime target. A `Live:` requirement still needs after-landing proof. Keep distinct landings distinct so a recent one cannot reset an old missing target. Emit ordered rows with item key, state, canonical repository, landing SHA, merge time, age, pending host/target pairs and reason, plus snapshot generation and completeness. At 24 hours exactly report that age without rounding, so a consumer can distinguish `>` from `>=`.

## Reuse

Use `context_sources.py::work_index` and the current host/receipt policy at `keeper_policy.rs::Deployment::proof` and `keeper_policy/deploy_pending.rs::Request::missing`. In `keeper_policy/deploy_snapshot.rs`, extract landing grouping before `Scan::proof` flattens path sets. Reuse `Scan::landing`, `part_changes`, `train_parts` and the existing object and range cache. Keep the existing aggregate response for close callers. Return a separate per-landing record with `item_key`, `repo_project`, `default_head`, `landing_sha`, `landing_time_utc`, `source_commit_shas`, `part_merge_shas`, `changes` (ordered status/path pairs), `hosts_by_target` and `retired_paths` proven absent at the pinned tip. Derive the timestamp by reading the committer timestamp from the actual landing commit through the existing object reader, never the topic commit or process clock. For a direct delivery, the tagged default-branch commit is the landing. Coalesce multiple tagged commits of one item delivered by the same landing. A missing timestamp stays unknown; unreadable change or path-retirement evidence makes the page incomplete. Keep the existing close aggregate output version and callers intact.

## Tests

- `inventory_reports_old_open_and_done_landings_without_closing` invokes the real authorized Keeper API from a Rust harness with local Git and fixture store. Assert exact landed timestamps and pending host/target pairs for open, done and part-only landings and no evidence, epoch, audit or state mutation. Reject a live-looking release that names the wrong ancestry.
- `inventory_uses_one_landing_identity_and_never_hides_incomplete_scans` exercises the Rust command and API with a PR-less direct commit, an alternate registration, an unrelated branch, a retired target, missing scan proof, duplicate citations and a subsequent new landing. Give the two landings different committer times and disjoint targets. Assert separate change sets, target host records and ages, one row per landing, and refusal to certify an unscanned or stale generation.
- `inventory_paginates_the_pin_and_preserves_age_boundary` drives bounded API pages at an injected UTC clock. Cover 24 hours minus one second, exactly 24 hours, one second over, unavailable timestamps, stale cursor, unauthorized role and `apply:true`. Verify an ordinary auto-close dry-run keeps its existing response.

## Non-goals

The sibling tasks `TRAIN-DEPLOYMENT-EVIDENCE-CLI-REPORT` and `LE-PROBE-BUDGET-POST-LANDING-EVIDENCE` own the public report and live probe budget. `LE-ROUTER-GO-RUNS-DEPLOY-EVIDENCE-GATE` owns gate placement and consumption.

## Acceptance

The Rust integration target executes all three cases against the small fixture and the authorized live dry run matches its recorded pin. Confirm the reporting/gate integration is tracked under `LE-ROUTER-GO-RUNS-DEPLOY-EVIDENCE-GATE`. CLI report formatting, live probe budgeting and changing the merge queue or settlement authority are outside this slice.
