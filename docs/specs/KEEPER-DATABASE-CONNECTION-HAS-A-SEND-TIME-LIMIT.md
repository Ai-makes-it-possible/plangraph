# KEEPER-DATABASE-CONNECTION-HAS-A-SEND-TIME-LIMIT

- plan_source. SHA-256 fc4b40524abe201cc592faabed403d0f757d680bb54abb907538bae753a4e4c4 of the source summary in Decision sources, without its label or trailing newline.
- base commit. d6079b45e15632335fd2a23dee57d70511bb38c3
- card SHA-256. f2479011da73008971c6997c0e01b43eb3694eda7e3282da4a782cad0304763c
- tree SHA-256. 0fe47dff8f3d9322d424a133957243bfbb54a0e6a5fbe32aa374a18fc19e814d
- evidence_after_deploy. After authorized rollout inspect seven days of completed writes and lost-connection and service restart logs. Show no dead-connection gap over 90 seconds and retain the relevant log locators.

## Dispatch prerequisites

- Held at dispatch false

## Objective

Bound a dead Keeper PostgreSQL connection with unacknowledged data to a one-minute send timeout by default.

Serves. WISH-PIPELINE-RUNS-BY-ITSELF.

Chain. Each Keeper connection gets its per-socket setting before taking work.

Takes in. Keeper DSN and default timeout.

Gives. Bounded write failure and the existing lost-connection signal.

Replaces. Dependence on the kernel retransmission default.

## Decision sources

Source summary. December 26 Keeper write standstill. The Linux retransmission timeout lasted roughly sixteen minutes. Default to 60000 ms with a connection-string override.

Use psycopg's conninfo parser through the Rust binding to detect `tcp_user_timeout` in either URI or keyword DSNs. Preserve explicit values including zero. Add the 60000 ms default as a connect option when absent. Preserve keepalives, connection and lock timeouts, DSN redaction, and failure classification.

## State and ownership

Bind once in the embedded daemon before its first connection. Cover write, advisory lock, ordinary read, committed snapshot and message LISTEN paths. Scope the wrapper to Keeper's interpreter and leave native libpq/psycopg error types visible to the existing lost-connection handling. Report the timeout and lost connection with redacted diagnostics. Let the existing restart path recover the lock and write connection.

## Call paths

- E1. Wire the Rust binding from `rust/plangraph-cli/src/keeper_policy/refresh_preview/python/daemon.rs::run_keeper_daemon` and test calls through `src/plangraph/keeper/db_pg.py::_connect` and `src/plangraph/keeper/messages_poll.py::read_messages`. Both connect via psycopg. Test the real installed embedded entry point with an isolated Postgres fixture.

## Reuse

Reuse `python.rs`'s CPython call wrappers and the existing handling in `db_pg.py::PgConnection`. The Rust path covers both observed connectors. The D-7358 merge valve is unnecessary.

Add exact source mappings using `rust/worker-core/src/writer_docs_map_snapshot.rs::fragment_path`. `rust/plangraph-cli/tests/keeper_pg_send_timeout.rs` maps to `docs/keeper-operations.md`.

## Tests

- X1. E1, changed. cargo target plangraph-cli::keeper_pg_send_timeout::every_keeper_postgres_connector_preserves_dsn_override. Asserts B1's default and explicit keyword and URI overrides on all actual connection roles, with DSNs absent from diagnostics.
- X2. E1, changed. cargo target plangraph-cli::keeper_storage_schema::connected_keeper_sockets_have_the_kernel_send_timeout in the Linux `postgres-fixtures` job. Asserts B1's kernel `getsockopt(IPPROTO_TCP, TCP_USER_TIMEOUT)` value on the actual libpq socket for each connector in the isolated daemon, including default, explicit nondefault and zero. Read the descriptor exposed by psycopg while the connection is alive in the Rust test binding. Separately kill the fixture backend during a write and exercise existing lost-connection reporting and restart. Use the job's disposable PostgreSQL service and a socketless HTTP server. The socket assertion verifies the timer configuration; closing a test backend verifies only recovery.

## Non-goals

Keep the existing read retry, advisory lock ownership and systemd restart policy.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | Bound a dead Keeper PostgreSQL connection with unacknowledged data to a one-minute send timeout by default. | X1 X2 |

Run the card check command and the PostgreSQL fixture job. Collect the evidence after deploy on the landed revision. Require green CI and review outside every writer family.

## Open questions

None.
