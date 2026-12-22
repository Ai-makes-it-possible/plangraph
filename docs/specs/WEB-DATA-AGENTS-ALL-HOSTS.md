# WEB-DATA-AGENTS-ALL-HOSTS

- plan_source. Batch brief ui-3 (the owner's web view batch), section plangraph:WEB-DATA-AGENTS-ALL-HOSTS.
- base commit. f953aecd96a9b63da2d524a0aa95a4b44593589d
- card SHA-256. bf20bfc8156b71a8122130e2ec0ec2e794bc6e58493d7b29377724e92a4fcd42
- tree SHA-256. 6bb1302b8daae9347e4b95b731abc150e67806870a849b13531ac5172890d2ea
- evidence_after_deploy. Output of `pg-spawnd agents-view --json` on the controller after the install, showing all three hosts, their `failed_sources` and no row for an ended run.

## Objective

The published agent list names the running agents of all three hosts, and one unreadable source does not hide the others.

## Decision sources

The batch brief. Decisions taken by the writer:

- One unit, not a second collector unit: `plangraph-agents-view.service` gets the network. It restricts socket families only: a user unit cannot load an address filter, and a private `/tmp` stops ssh.
- `readable` is true when at least one source was listed or parsed in this collection. A host that does not answer is `readable: false` with its reason; its kept rows stay in `agents`. The present page therefore shows such a host as unknown, not as current.
- An absent source directory is a failed source with reason `missing`; it no longer hides the host.
- A record is judged by every identity it holds (cgroup, child, supervisor, external owner and child). One live identity proves life; death needs every probe to prove it; anything else is `unknown`.
- A Claude job or a launcher session record is alive only when the daemon roster has a running worker for it (`row_is_live`). An unreadable roster gives `unknown`; a roster that is there but cannot be read or has not the form of one is also the failed source `claude-roster`.
- This computer is listed under the name the registry `hosts.json` beside the hosts file gives it (`self`), else under its host name, and a hosts-file entry or earlier row that means it is not listed a second time.
- A process that has exited and is not reaped (state `Z` in `/proc`) is dead.
- A host configured with `state_dir` is read there with `pg-spawnd agents-view --state`.
- A broken host configuration keeps the hosts of the last written file with their rows: `readable: false`, `stale: true` and the failed source `host-config`. Without an earlier file it is one `unknown` entry naming that source. A configuration that is gone while the last written file names other hosts counts as broken, with the source word `missing`; only without such a host does a missing file mean there are none (to remove them all, write `{"hosts":{}}`).
- Mirrors of another host's run (`is_origin_copy`) are left to the host that runs them.
- Row fields added by this item are listed in the schema's `data_fields`, apart from `fields`: the frozen Python renderer and its tests compare the `fields` set exactly, so the old page is unchanged.

## State and ownership

`pg-spawnd agents-view` owns `~/.local/state/plangraph/agents-view.json`. The previous file is the only store of last good rows. `age_s` of a kept row is its age at `collected_at`. `stale` is true when `collected_at` is older than 900 seconds or the host configuration is broken, recomputed at publication.

## Call paths

E1. `rust/pg-spawnd/src/agent_view.rs::local` collects one host. E2. `rust/pg-spawnd/src/agent_view.rs::execute` merges the remote hosts collected by `agent_view_remote.rs`, run by `deploy/systemd/plangraph-agents-view.service`. E3. `src/plangraph/render.py::_published_agents_view` through `--publish` into `src/plangraph/web/page_agents.js`.

## Reuse

`rust/worker-core/src/slots/liveness.rs::GroupLiveness` and its Linux and Windows probes; `rust/pg-spawnd/src/session/restart/lifecycle.rs::row_is_live`; `rust/worker-core/src/run/record.rs::is_terminal_status`; `rust/worker-core/src/run/review_signal.rs::is_origin_copy`; the existing `remote` SSH collection.

## Tests

- `agent_view::tests::one_unreadable_source_keeps_the_rows_and_names_the_failed_one` (E1, fails at base).
- `agent_view::tests::a_run_with_a_dead_process_is_absent_and_an_undecided_one_is_unknown` (E1, fails at base).
- `agent_view::tests::a_claude_job_or_session_runs_only_with_a_live_daemon_worker` (E1, fails at base).
- `agent_view::tests::a_silent_host_keeps_its_last_rows_with_their_time_and_its_reason` (E2, new).
- `agents_view_cli::the_schema_accepts_the_real_output_and_a_silent_host_keeps_its_data` (E2, new, drives the built command).
- `agent_view::tests::repairs` and `agents_view_remote_cli` (roster form, exited process, remote `state_dir`, broken host configuration).

## Non-goals

The new web interface; serving the files; interactive sessions that have no job or session record; any Python or page change.

## Acceptance

The card's `check_cmd` passes. On the controller the three hosts are listed, a host that is switched off shows its reason with `collected_at`, and ended runs are gone.
