# LE-DUPLICATE-WRITERS-FOR-ONE-BATCH

plan_source: Keeper digest, landed f23e983a7 and 511f98cc2, and router rules 2.16 and 7.1. The current role policy and incident require orchestration-only controller placement for native writers.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: c7b98df7994dc6963a031b626573b155a98ff24c09b2193a511ec1d2182d5891

tree SHA-256: 65c1d175bfa457b896e6f3ad5653304ef96204172d587f0adfa48b3aa6e85f3f

evidence_after_deploy: Race two placements on distinct work hosts, cancel the winner on its owner including a pre-existing controller run, and attach the unique fleet listing plus confirmed release and replacement.

## Objective

Give each native writer batch one fleet-wide owner until its process tree has been confirmed stopped.

## Decision sources

At base `native_batch_admission::check_scope` already compares refs and item keys against known active records and `records_ps::list` deduplicates known mirrors. A checked list alone supplies no atomic cross-dispatch reservation. The released origin queue row explicitly stops participating in the check (`native_batch_admission.rs:32–38`). Native MCP cancel delegates to `placement::owner_control` via `jobs.rs:16–19`, and the compatibility CLI still enters Python (`src/plangraph/spawner/cli.py:694–703`). Host intent comes from `HostEntry::orchestration_only` and the corresponding native placement policy.

## State and ownership

Use one dispatcher owner for a repository's admission, resolved from existing fleet configuration, even when the request originates on another host. Persist a single reservation generation with the proposed run ID, repo identity, canonical push ref, item keys and placement state under the owner admission lock. Acquire before placement and transfer the same generation to the target. Queued, starting, running and cancel-pending generations own their scope, including across a missing receipt. Release a refused or failed pre-start only after confirming no target took ownership. Release a started run only after the owning host confirms terminal state and the matched process group is gone. Recovery replays the same generation against owner receipts. Dispatcher failure, unknown owner, lost connection and stale generation yield explicit refusal rather than independent placement. Dry runs do not reserve.

## Call paths

Exercise ordinary CLI and MCP spawn, retries, continuation and target registration through the existing lane admission mechanism with the reservation proof. Return the winning run ID on either qualified item intersection or a same-repository push-ref conflict. Exclude orchestration-only hosts before selecting a target, including explicit/fallback placement, while permitting owner control for older controller runs. Send native cancellation to the validated owner and reuse the recorded process-start identity and existing group termination. Poll for confirmed exit within the command budget. Return pending/unavailable on timeout or disagreement and keep ownership. Repeated cancel on a settled run returns that terminal state. Preserve cooperative landing-stop behavior as a distinct entry. CLI and MCP ps each render one owner row per run ID; a mirror can enrich location diagnostics but cannot override a verified terminal owner row. Keep legacy non-native verbs on their existing path. Transition native operational CLI handling via one Rust invocation line in the displaced Python path, with deletions only otherwise.

## Reuse

Use the existing `lane_guard::record_keys`, `records::checked_runs`, `run_owner_client::View`, `writer_control::supervisor_guard` and `pg_worker_core::run::group::stop_group` contracts. Extend the existing owner record rather than adding a second run roster.

## Tests

- `two_dispatchers_cannot_place_the_same_native_batch` races overlapping keys and refs through real launch admission, including the interval after queue release but before target registration.
- `native_cancel_waits_for_owner_process_tree_and_keeps_pending_scope` drives CLI and MCP cancels for local, remote and legacy controller ownership, with owner loss, repeated cancel and stale process identity.
- `fleet_ps_counts_one_owner_row_and_controller_is_ineligible` drives listing and placement with mirrored, stale and current records and verifies controller rejection.

## Non-goals

Rewriting the attended feeder, deleting old controller records and cancelling a non-native seat are outside this item. Rust code and Rust tests only under D-7207.

## Acceptance

Run the card checks and the observed two-host placement/cancellation canary. A replacement with overlapping scope can start only after owner-confirmed release.

Integrate the shared spawner CLI and ps changes with the host readiness plan. Keep one owner-backed run projection.
