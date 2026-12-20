# LE-CONTROLLER-POLLS-DELL-OVER-SSH-17-TIMES-A-MINUTE

plan_source: Keeper digest and D-7216. The baseline traffic and caller names come from the incident; run-b53a0931 is the referenced research result.

base commit: e75569ca387213a86155c6c1a8727b4f225d4b9a

card SHA-256: 33ded5e717c13e2ee88c44ec79ec5a361067e8239b211fa13eb05f7db36cb4e0

tree SHA-256: 97799ee00969462bbf7815dd78d5e6a5ef67abe801666c6cb7bda90a64558f6f

evidence_after_deploy: Compare two 24-hour windows by host and caller, report new connections, channels and application bytes, and verify the drained-host interval in the producer and controller logs.

## Objective

Bound recurring host readiness and run-list traffic and measure bytes and sessions by caller.

## Decision sources

The configured host registry owns host ID and transport. Add a boolean `drained` with a default of false to `rust/worker-core/src/hosts.rs::HostEntry`. It is the sole explicit drain intent for this poll and excludes new placement. The scheduled unit currently invokes Python (`deploy/host-ready/host-ready.service:10`), and `host_ready_source.py:784–796` constructs run and served-leg probes. Python `remote_ps.py:151–176` runs remote Python. At base the Rust `placement_admission::read` already understands dated readiness files and `run_owner_client::View::collect` reads incremental owner pages. Use the existing readiness freshness contract; read the live registry and the landed test before changing placement consumers.

## State and ownership

The worker-side readiness producer writes one versioned compact document per host under the existing configured state root. It includes host ID, sample time, readiness and reason, admission counters and required capability stamps. It contains no command output or run data. Publish by atomic replacement with byte limits and backwards-compatible placement fields. The controller owns a last-attempt timestamp per host, kept across restarts under a short file lock, and validates host identity/schema and freshness. Mark an unavailable or stale sample unknown. As soon as drain intent is set it excludes placement. A drained host receives at most one recurring remote request in 600 seconds, including a failed attempt. Share the schedule across periodic callers and refresh/list operations, allowing configuration-triggered enrollment when the host is explicitly undrained. Releases of the schedule lock leave an attempt reservation with a bounded lifetime.

Use a managed SSH control socket per configured host/transport identity and a bounded connect and command timeout. Keep sockets in a private runtime directory. Track opened connections separately from SSH channels, attempts and transferred stdout/stderr bytes. Attribute per request to fixed caller IDs for readiness, run summary and other migrated polls, and report host totals for reconciliation with the incident measurements. Label these as application bytes, with total network bytes paired from host/SSH observations. Counter records have bounded retention and contain neither payload nor SSH credentials.

## Call paths

Enroll the readiness timer on keeper and worker roles through the manifest. On worker roles it publishes host-local status only. On the keeper role it publishes local status and performs the bounded controller refresh. Role traits select these modes without a host-specific override. Replace recurring probes with one small status read. Use a maximum 16 KiB readiness reply, a bounded page size and continuation cursor for owner run summaries. Run rows allowlist ID, owner/host, role, state, times, item keys, reason code and parent; preserve existing ps flags and row compatibility while removing brief and raw log content from periodic responses. Explicit detail reads remain owner-scoped and on demand. Bridge the existing periodic Python entry and list helper with one Rust invocation line per file and deletions of the displaced code. Preserve unrelated host-ready maintenance, test-tools and cargo cleanup paths. Keep producer and consumer revisions compatible while hosts roll forward.

## Reuse

Use `pg-host-readiness::run`, `placement_admission::read`, `run_owner_client::View` and `records_ps::list`. Reuse registry transport selection and current owner-pagination rather than download a directory of run records.

## Tests

- `scheduled_host_poll_reads_one_small_snapshot_and_backs_off_drained_host` drives configured transport and repeated invocations at 0, 599 and 600 seconds, including one failed connection and concurrent callers.
- `fleet_ps_projects_brief_free_pages_and_reports_caller_traffic` drives the public readiness/list paths against large legacy records and verifies response limits, paging, attribution and single-host connection reuse.
- `placement_rejects_stale_or_misattributed_status` uses the normal snapshot reader and verifies that stale, unavailable and mismatched samples cannot admit a run.

## Non-goals

Placement ranking, one-off diagnostics and SSH policy outside these paths retain their existing behavior. New implementation and tests are Rust under D-7207.

## Acceptance

Run the card checks, including the library deploy-manifest tests in `rust/plangraph-cli/src/deploy_manifest/tests.rs` that assert the host-ready service entry point. Read back the live counter deltas, response sizes, drained-host cadence and status freshness. Report the shares measured for each recurring caller.

Integrate the shared spawner CLI and ps changes with native batch exclusivity. The readiness slice owns the read projection, while native batch exclusivity owns canonical ownership and cancel.
