# LE-SPAWNER-COMPACT-REPLIES-AND-CWD-CHECK

- plan_source. Keeper item plangraph:LE-SPAWNER-COMPACT-REPLIES-AND-CWD-CHECK as given in the spec brief; SHA-256 of its title line 5c9ae77f0ece4127f9928fd21a913c4b256d340f2d3dfa9ec5d0c96b4768fc77.
- base commit. 449f75c430c5e0fab1cdc0fe165feb2d920c79de
- card SHA-256. 19cdeacfe95a77bfdb0e1614a25966b1bfb45af2aa261c1a39f0094218ac7add
- tree SHA-256. 4c89d907b02fdbba72058093c368f3e327283d32d1c42b11c08074908098a7ed
- evidence_after_deploy. One `plangraph_agent_spawn` call to the `pg-spawnd` server with `cwd` set to a fresh `git init` directory is refused with `no_origin_main`.

## Dispatch prerequisites

- Held at dispatch false

## Objective

In `pg-spawnd`, a default spawn or status reply stays under 2 KB, and a cwd that has no origin/main is refused by that name.

## Decision sources

What stands on the base: `records.rs::mcp_receipt` already returns only the run fields unless `verbose` is true, and `verbose` returns the full record (`records::tests::mcp_status_list_stays_within_receipt_line_limit`). It cuts each value at 2048 characters, so one long reason passes 2 KB. A cwd with no origin fails later in the adapter as `base_stale: fetch_failed` or `base_stale: git_failed`.

Decided:

- `mcp_receipt` bounds the reply about one run by its serialized size, as `mcp_run_text` sends it: a `fetch_cmd` over 600 bytes is left out, and `reason` is cut on a character boundary until the text is under 2048 bytes, down to nothing. Both stay in full in the record at `record_path`.
- `spawn.rs::spawn` checks a named cwd (`cwd`, else `card.cwd`) before any routing and before both checkout paths. It refuses with `no_origin_main` when the cwd is a git checkout and either has no `origin` remote, or has neither `refs/remotes/origin/HEAD` nor `refs/remotes/origin/main` and `git ls-remote --exit-code --heads origin refs/heads/main` exits 2. That call runs under `pg_worker_core::host_command::capture` with a limit of 30 seconds.
- A directory that is not a git checkout, an origin that is unreachable or does not answer within that limit, and a clone whose default branch is not main keep today's behaviour.
- The refusal is recorded like the other admission errors there, and its text says to add an origin with a main branch.

Open point (owner): the server in `.mcp.json` is the Python one. It already returns compact receipts (`src/plangraph/spawner/mcp_limits.py::run_receipt`) and still refuses such a cwd as `base_stale`. Options: (a) accept that both changes are live only through `pg-spawnd`, default, and build this; (b) grant a D-id for the Python lines.

## State and ownership

The check only reads the checkout.

## Call paths

- E1. `records.rs::mcp_receipt`, reached by `mcp_run_text` for spawn, status and result.
- E2. `spawn.rs::spawn`, the MCP spawn entry.

## Reuse

The receipt and `record_validation_error` as they are; `workspace_resolver::git_command` for git calls, as `empty_diff.rs` does.

## Tests

- X1. E1, changed. cargo target records::tests::a_default_status_reply_is_under_two_kilobytes. Asserts B1's serialized size under 2048 bytes for a finished record with a run id, a head and a fetch command, once with 10 KB of multibyte text as reason, once with 10 KB of quotes, backslashes and control characters, and once with a 2 KB fetch command.
- X2. E1, preserved. cargo target records::tests::mcp_status_list_stays_within_receipt_line_limit. Asserts B2's full record with `verbose`.
- X3. E2, changed. cargo target spawn::tests::a_cwd_without_origin_main_is_refused_by_name. Asserts B3's reason for a checkout with no origin and for an origin with no main branch.
- X4. E2, preserved. cargo target spawn::tests::other_cwds_pass_the_origin_check. Asserts B4's pass for a clone with origin/main, a clone with another default branch, a plain directory and an origin that stalls past a limit of one second.

## Non-goals

No change to the Python CLI, the Python server or `base_fresh.py` (both new behaviours are in `pg-spawnd`, D-7207), to route replies or to what the run record stores.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | The default `pg-spawnd` reply about one run is under 2 KB. | X1 |
| B2 | E1 | With `verbose` true the full record comes back. | X2 |
| B3 | E2 | A `pg-spawnd` spawn with a cwd that has no origin/main is refused with `no_origin_main` and no leg is tried. | X3 |
| B4 | E2 | Other working directories are admitted as before. | X4 |
