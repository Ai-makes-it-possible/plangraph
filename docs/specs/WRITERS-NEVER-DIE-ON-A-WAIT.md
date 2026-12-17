# WRITERS-NEVER-DIE-ON-A-WAIT

plan_source: Accepted pipeline plan v1.1, A4 (§3). Keeper key confirmed against the captured item index.

base commit: 9b942c361cfe597f91bce5c4d73be8ab06c5d430 (main, D-7251)

card SHA-256: 48b47c6675b992107504acf49527a5bbfe70fd55b22fc0c13e4f1804b10d492f

tree SHA-256: 14369ea982c081490fb229aa5a7ecf34fd9d36fb27ac6488e7fa1617c40f392a

evidence_after_deploy: Replay ten synthetic fixed-folder cards through the installed spawner with controlled capacity, then replay an operator-supplied bundle and attach the queue drain, floor and exact-start receipt summary.

## Objective

Admit or queue ten fixed-folder writer cards and execute each exact pinned commit on a registered checkout while respecting the RAM floor.

## Decision sources

- Accepted plan §3 A4, MAP2 A4 and plan review r1 B18/A3/A4 require a registered alternate checkout, exact head, real start and bounded drain. `rust/worker-core/src/hosts.rs::RepoEntry` supplies canonical repository registration and host checkout mapping. The existing public identity allowlist and transport selection are in `src/plangraph/spawner/overflow.py::repos_public` and `target_checkout`. Resolve the origin checkout and target under the same registered repository ID before forwarding any bytes. An explicit writer checkout with uncommitted changes stays ineligible for transfer.
- `src/plangraph/spawner/seat_spawn.py::admit` currently recognizes an eligible explicit folder and calls `overflow::clean_checkout_head` after choosing a remote target. The queue loop permits a local fallback via `last_resort` for explicit implement cwd. Pin a clean checkout before queue admission, retain that ID through all probes, and require a passing memory floor for any host that will start the card. Read free memory and RAM reservation/floor from current role-specific readiness and registry inputs. Recheck immediately before start on the executing host; an unknown/stale sample is a capacity wait.
- Use the existing owner queue deadlines and poll settings from `docs/operations/spawner-admission-queue.md`. Drain by the configured admission deadline. Report typed expiry with `retry_at` if capacity never clears. Within a draining host reserve under the existing admission owner before another queued card can consume the same headroom. New arrivals may use only remaining headroom.

## State and ownership

The controller's existing `_open_queue` / `_close_queue` in `src/plangraph/spawner/seat_spawn.py` own the queue record, deadline, owner PID/start identity and cancellation. The fixed-checkout Rust admission input and result carry the pinned full commit and registered repository ID. Save those fields in the current placement detail. Hold a per-attempt source pin until launch receipt or terminal cleanup. Preserve the stable queue ID and its original deadline across probes. A forwarded worker returns a capacity refusal to the controller rather than opening a second queue. The target uses the existing per-attempt staging and returns the verified actual start commit. On expiry, cancellation, refusal or failed transfer release capacity and staged refs; on crash use existing stale-owner reconciliation and placement cleanup, retaining the pinned identity as evidence. Dry runs report eligibility without staging, queue mutation or reservations.

## Call paths

CLI spawn and the supervisor MCP `rust/pg-spawnd/src/placement.rs::checkout_spawn` forward to the same explicit writer admission. Extract the fixed-folder eligibility, early pin, per-attempt recheck and capacity selection into the Rust admission port, retaining the queue lifecycle and transport. Replace the existing placement policy calls with the Rust command at the existing `seat_spawn::admit` and `overflow::remote_spawn` boundaries, with one added call line per Python cutover commit, with `Python-Edit: D-7250 Rust command cutover`. Use the same typed result for local launch, alternate host launch, forwarding and every queue retry. A later source HEAD move must neither change a queued card's authoritative commit nor run in place at that new head. Port the affected refusal path in the same cutover. Review-seat launch inventory has no affected rule; fixed-folder cards here are writers.

## Reuse

Reuse `src/plangraph/spawner/overflow.py::stage_checkout_commits`, `remote_spawn`, and the landed equivalent of `287679037`, commit `7ba56da30`, which provides the no-transfer-ref fallback in `rust/pg-spawnd/tests/overflow_placed_base.rs`. MAP2 also cites unlanded `1b5e9b119`, which is the native writer's post-start build, review and check waiting work. That branch begins after this explicit-checkout admission. Preserve that existing scope in the umbrella and keep this slice on main. The unlanded placement-load change ranks hosts, while the acceptance condition here depends only on registered eligible targets, their floor and the pinned head.

## Tests

- `ten_fixed_checkouts_drain_at_pinned_commit_after_floor_recovers` drives production CLI and supervisor MCP into fake target launch and clock seams. Admit or queue ten distinct IDs, move source HEAD during the wait, hold all hosts below floor, then release capacity in waves. Require ten actual starts and ten unique receipts at the original full SHA, target registry match and floor at each start, with all queued work drained by a 30-second fixture deadline. Assert headroom minus admitted reservations never crosses the configured floor.
- `fixed_checkout_refusal_and_crash_release_reservation` drives the same entry points with wrong repository identity, missing registered checkout, dirty source, lost owner, cancelled wait, expired deadline, refused target and mismatched head. Assert zero launches in refused cases and no staged ref or capacity leak.
- `fixed_checkout_preview_is_read_only` drives the CLI dry-run branch with exhausted capacity and observes the placement refusal without creating queue state. Retain the existing no-transfer-ref and same-repository coverage in the two regression targets.

## Non-goals

Retain current routing and review authorization. Post-start native build, review and CI waits keep their own lifecycle.

## Acceptance

Run the focused Rust tests in the card. Replay the controlled capacity fixture and require ten verified starts, stable repository and head, and a recorded deadline and free-memory observation for each queued card. Attach the sanitized bundle summary.

The card and tree name the complete implementation write set. Add source-to-doc mappings for the new Rust paths. The implementation uses synthetic fixtures. A protected replay bundle remains outside the repository. Any protected gate-path edit requires `Gate-Edit: D-7247`.

Ship with: none (fixed-folder placement is independently testable and A12 has earlier priority)
