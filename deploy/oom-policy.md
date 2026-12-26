# OOM policy (D-5075)

The earlyoom regexes are templates: nothing here installs them. Host sync installs the unit files.
Not deployed by these templates or repository tests: applying daemon isolation
requires an operator; merged/deployed status is not established here.
Use the contents of `earlyoom/prefer.regex` with earlyoom `--prefer` and
`earlyoom/avoid.regex` with `--avoid`. These are process-name regexes;
Linux comm names are limited to 15 bytes: the keeper matches `plangraph-keepe`.
Preference is not immunity and does not override cgroup memory limits.

## Who is killed first

A higher `oom_score_adj` dies earlier; the program's name does not decide it.

| Processes | Score | Set by |
| --- | --- | --- |
| Writers, reviews, builds and checks | 500 or more | The launch class (`worker-core` `priority.rs`), the sccache unit, the `opencode-memory` drop-in |
| Orchestration sessions | 200 or less | Their daemon unit or the shell that started them; they take no launch class |
| Keeper | 100 | `plangraph-keeper.service`; a user unit cannot go below its user manager without root |

A unit score applies from the next start of its service. A `claude --bg` session that does
writer or review work has the daemon's score, like an orchestration session.

## The earlyoom root step

The operator sets `--avoid` from `earlyoom/avoid.regex` in `/etc/default/earlyoom` and restarts
earlyoom; setup never writes it. On the keeper host `plangraph setup check --component oom-order`
reports `missing` until that file avoids the Keeper. `PG_EARLYOOM_CONFIG` on the registry
entry names another file.

## Which process was killed

The `host.memory` oversight check reads each host's kernel and earlyoom kill lines of the last
hour. Each data row has `killed`, with `process`, `pid`, `by`, `at` and `class`: `keeper`,
`orchestration`, `writer-or-review`, `build`, `session` or `other`. A host with kills gets one
warning. `session` is a session-named process that earlyoom killed; earlyoom logs no score
adjustment. Where the system journal cannot be read, `killed` is null and the check is blind;
the operator adds that user to the `systemd-journal` group.

## Detached daemon option

From the user's login session, not a nested herdr service:

```sh
systemd-run --user --scope --unit=claude-bg \
  -p OOMScoreAdjust=200 claude --bg
```

The user manager creates a sibling scope outside herdr-server's cgroup;
verify `/proc/$PID/cgroup` before relying on isolation. A scope tracks its
processes, not a daemon readiness protocol. For a persistent foreground
daemon use the repository's `deploy/systemd/claude-daemon.service` template instead:
it has `OOMScoreAdjust=200`, `KillMode=process`, and no embedded secrets.
Do not install or restart either option as part of repository tests.

Pytest auto defaults to min(4, CPUs, memory GiB); the environment variable
`PYTEST_XDIST_AUTO_NUM_WORKERS` can lower this cap; invalid values use the default. Explicit `-n` remains
an operator choice. On memory-constrained hosts use at most `-n 2`, including
when auto would select four workers.

## Router-owned live probe script specification

Verified wiring covers the SpawnerRunner default factory and the Rust launch class.
Shell writer/seat/review launchers remain unverified; the following
steps are acceptance requirements, not claims of implemented launcher coverage.

Run only in an approved disposable memory-pressure window, with a
second authenticated session and an external timeout/cleanup watchdog. Do not run in CI.
1. Record PID, start time, cgroup, oom_score_adj, and health endpoints for
   herdr, keeper, and the daemon; verify the daemon is outside herdr's cgroup.
2. Launch a bounded disposable hog through each writer/seat/review launcher;
   have it fork once and record both scores before allocating. Require >=500
   and unchanged launcher score. An EACCES event is a failed probe, not success.
3. Increase allocation in measured increments under the router's approved
   ceiling until earlyoom kills the hog first. Capture earlyoom journal and
   kernel victim records; abort if service health degrades or the timeout fires.
4. Assert the original herdr/keeper/daemon PID+start identities and health
   survive, and a subsequent writer can start. Kill/reap remaining probe
   descendants by recorded identity and retain timestamped evidence.
Repository checks verify child/descendant scores, unchanged parent score, and template/regex contracts, not live earlyoom preference or `claude --bg` isolation; live-pressure survival evidence comes from the item's router-owned probe, not from this PR (a cgroup-only test cannot prove global kernel-OOM survival).
