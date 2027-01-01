# Fail-closed PreToolUse guards

`guard-hook GUARD TIMEOUT_MS PATH` forwards the guard's healthy result,
including structured denials and exit-2 denials. It runs Python guards through
the host Python interpreter and runs native guards as executables. Infrastructure
failures exit 2. The runner emits `GUARD-OUTAGE` once per guard outage and writes
the incident to `$FLEET_STATE_DIR/guard-outages/GUARD.alert`. A subsequent
healthy policy result clears that marker. The collector of host logs can also
read the first notice from the hook's stderr.

The Bash runner refuses a `pgrep -f` or `pgrep --full` (including long-option abbreviations) command inside a
shell wait loop, including common wrappers and substitutions. These searches
can match other writers on the same host. Have the producer write a file
marker, then run `plangraph wait files --result done.json --deadline 3600`.

Use Claude Code 2.1.295 or newer and set `onFailure` to `block` on the
effective PreToolUse entries. This covers a runner that Claude Code itself
cannot start or run within its timeout. Allow the runner to time out first so
it can record its incident. A host already using `context_guard.py` can pass
that file. A host with per-session thresholds uses `ctx_guard_session.py`.

For a scoped fleet rollout, use the tested hook entries from the effective
settings fixture for the host version. Replace the managed Bash, context,
and turn-budget entries. Preserve other hook registrations when layering the
settings. Verify the effective entries on each deployed host.

- [Claude Code 2.1.323 settings fixture](../rust/pg-hook/tests/fixtures/claude-hook-settings/2.1.323.json)
- [Claude Code 2.1.329 settings fixture](../rust/pg-hook/tests/fixtures/claude-hook-settings/2.1.329.json)

## Pushes that skip their hook (rule 3.55)

The Bash guard screens `--no-verify` and effective `core.hooksPath` overrides
for pushes to `land/`, `batch/`, `lane/`, `train/` and `codex/batch-`.
It also screens Git's dry-run flags `-n` and `--dry-run` and identifies dry runs
in its diagnostics. Ordinary pushes and bypasses proved to target only
unprotected refs keep their existing path through the guard.

For a scoped exception, the tool event's session and working directory must
match a current host launch record and the checkout Git resolves. The Bash
guard proves one positive branch update to the configured push endpoint.
It checks Git's effective remote, refspec and branch settings, and proves the
branch is absent or the local commit fast-forwards its current remote tip.
Force, deletions, mixed refs, bulk operations and unresolved scope are refused.
The refusal names rule 3.55 and directs the session to routing.

### Check a scoped grant

`plangraph push-grant check --ref REF --item KEY --session SESSION` reads the
committed routing ledger. It returns 0 for a live match, 2 for a policy
refusal, 3 when authority is unavailable, and 64 for incorrect arguments.
The Bash guard supplies its own verified scope. Handoff-check uses the same
grant and lifecycle decision for cited grant IDs.

The Unix host policy lives at `/etc/plangraph/push-grant.toml`. Version 1
requires `schema_version`, an absolute `data_repo`, the routing `remote_url`,
a `project` and `legacy_bindings`. A binding holds `grant_id`, a full branch
`ref`, the qualified `item` and either a positive `pr` or `pre_pr = true`.
The Bash guard also requires `push_url`, the separately governed push endpoint.
Endpoint reads support HTTPS and absolute local repositories.

The host launch registry at `/etc/plangraph/push-guard-sessions.toml` has
`schema_version = 1` and `sessions` entries with `session_id`, the canonical
checkout `cwd`, one qualified `item` and `expires_unix`. The host owns the policy
files, their directory chain and the protected routing checkout. No grants or
session records ship with this feature.

The ledger reader checks live main against the tracking ref, reads
`router/docs/decisions-log.md` by commit, and checks main again within the
same five-second deadline. The table is newest first. A positive GO above a
grant can end it through the same grant ID or bound PR. Unavailable authority,
uncertain rows, a stale tracking ref and queue-era bypasses all fail closed.

```mermaid
flowchart LR
    Bash["Bash push and trusted launch scope"] --> Grant["Rule 3.55 grant decision"]
    Handoff["Handoff card session and cited decision ID"] --> Grant
    CLI["Read-only push-grant check"] --> Grant
    Main["Live routing main and committed ledger"] --> Grant
    Legacy["Host-owned legacy lifecycle"] --> Grant
```
