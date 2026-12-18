# Start a plan-order part

`plangraph launch writer --card part.json --prompt-file brief.md` submits the
prepared writer brief to the implement route. The card names the source
checkout in `repo` and the ordered part roster in `item_keys`. A regular
writer card gives the full commit in `head`. A native writer card uses
`run_kind: "native-codex"` and `base_ref`, with an optional full `head`.

`plangraph launch seat --card part.json --prompt-file review.md` sends the
part roster and the exact `diff_ref.head` with the review request. Include
`diff_ref.repo` and `diff_ref.base` in the card. The spawner selects seats
that can inspect a repository and starts them in a disposable checkout of
the requested head. Both commands return the spawner's JSON receipt and exit status,
and accept `--state` and `--parent-session`. The launcher starts with a
zero-second completion wait. Use the receipt's run IDs to follow the runs.

Install the package on each host, then use `python -m plangraph.spawner.cli`
(or `python tools/plangraph-spawn.py` from a source checkout). No central keeper
or Temporal service is required for this slice. **Grok and Muse:** `omniroute-grok-4.7` uses `omniroute/gc/grok-4.7` for review only (catalog `grok`, seat `xai`) and remains manual-only. D-5113 admits Muse routes automatically unless policy excludes them; their catalog family is `muse` (seat `meta`). Explicit `--leg` picks still need an audited `--override-reason` of at least ten characters; host checks still apply. Runtime rows derive from `DEFAULT_LEGS`, not AA seeds. Routing carries qualified catalog tiers through utility inputs and CLI JSON, retaining declared tiers when no qualified row exists. `plan_spawn(catalog_rows=...)` injects the same snapshot for tier projection and admission. Free precedes subscription and paid even with partial benchmarks; no new family preference list is added. An `agy/` effort-model override resolves to its explicit effort leg even when a routed leg shares that model.
```bash
python -m plangraph.spawner.cli route --card @card.json --role implement --json
python -m plangraph.spawner.cli spawn --card @card.json --role implement "Implement the card"
python -m plangraph.spawner.cli spawn --card @card.json --role review --review-of run-ID "Review"
pg-spawnd ps
python -m plangraph.spawner.cli result run-ID
```
Cards may also be inline JSON; `spawn --prompt-file FILE` replaces the prompt argument for prompts over the argv limit; it reads UTF-8, strips a BOM, and a bad file exits 2 with a `prompt_file_*` or `prompt_input_*` refusal. `card.context` (`path:start-end` slices, at most 64) is inlined as a CONTEXT PACK for inline-only legs (cap `PLANGRAPH_CONTEXT_PACK_MAX_CHARS`, default 60000; built once per spawn, each slice file read once and passed through `redact`; a secret-looking name, a `.git` part or an untracked file is skipped with a `context_path_refused` warning; with entries, no git work tree, a symlink loop or too many entries refuse the spawn (without entries a failed listing only adds `big_file_scan_skipped`); a range past the end of the file adds `context_range_past_eof`) and a brief naming a 400+ line file without a slice adds a `big_file_unsliced` warning (D-3622, D-3649). `route --leg-scores` adds the catalog intelligence of each routed leg; `--state PATH` precedes the verb; otherwise
`PLANGRAPH_SPAWN_STATE` or the XDG plangraph state directory is used.
`spawn --cwd PATH` or card `cwd` selects an absolute existing Git checkout;
relative, missing, non-checkout and conflicting flag/card paths are refused.
Without either, the caller's cwd is unchanged. The selected path is recorded in
`record.cwd` and passed to the runner; `completion.head_sha` is that checkout's
HEAD at completion; a review without its own checkout (the spawner's default cwd, or never launched) reports its diff_ref head or none (`notify.reviewed_head`). Review records also carry it as `head_sha`, and `seat_verdict --head` checks it even when response artifacts are present. Python review dispatch records the brief digest and the serving attempt's response finish reason for [train delta admission](../landing-train.md), and witness routing checks the [rendered gateway provider](../opencode-gateway.md).
An implement run can place an explicit cwd on a ready registry worker when the cwd belongs to a registered public repository and the worker has remote placement enabled. The controller bundles commits missing from origin, pins the selected HEAD, and starts a fresh worker worktree from that commit. Commit any local changes first or use a `native-codex` card. The controller records the reason if it has to run the work locally. On completion, the placed receipt reports `head_sha` and `fetch_cmd` for fetching the result from the worker. Remote placement checks every contributing repository against the public allowlist. A supplied `diff_ref` requires `repo`. Run worktrees retain `selected_cwd` for fresh attempts and fixer continuations even after the parent's attempt is pruned; legacy records recover the service's default checkout. Cwd must be a checkout root with a committed HEAD and is stored as its resolved absolute path. Validation runs once off the async loop; checkout Git operations ignore repository redirects, injected config parameters and alternate object directories.
`--dry-run` plans without a child. Spawn returns a `wait_cmd`:
`plangraph-spawn wait RUN_ID` (add `--timeout SECONDS`; omit it to block indefinitely). It names the command that runs on the spawning host: the checkout's executable `tools/plangraph-spawn` by absolute path, else `plangraph-spawn` on PATH, else `python3 -m plangraph.spawner.cli`.
Never use `pgrep -f` wait loops, including in writer/seat briefs: they can match
the waiting shell itself. Wait reads atomic run records, not process names;
its timeout stops waiting, not the writer. Process waits use `plangraph wait-pid`
(exact `--pid` or `--pid-file`, never a process-table cmdline scan), and
`host_ready` probes non-unit sessions with `plangraph wait-pid --check --pid-file`
for `.pid` targets or exact `pgrep -x --` otherwise.
Set `env.PG_SESSION_UNIT` to a systemd unit, `.pid` file path, or exact process
name (`comm`) to include a session probe. See the
[WSL readiness and rollout notes](../host-tools.md#three-host-writer-and-review-rollout).
Migration note: a legacy `overflow-hosts.json` `session_unit` is no longer read; readiness
takes the session from `env.PG_SESSION_UNIT` in the host's registry entry, and without it the
session probe is skipped. Move the old value there, and replace a `pgrep -f` command-line
substring (no longer matched under `pgrep -x --`) with a systemd unit name
(`.service`/`.scope`/etc.), a `.pid` file path, or the exact process name (`comm`).
A queued admission is rechecked for cancellation before placement, removed when a host accepts it, and finalized as failed if admission raises an exception. A native writer waiting for a build host records each worker refusal in its queue entry.
An acceptance needs a `FILES READ:` line naming an opened repository file. Missing file evidence advances to the next leg in the same run, as do quota refusals, including zero-exit CLI refusals. `--no-fallthrough` stops after the failed leg and retains its reason. See [review quota fallthrough](../review-quota-fallthrough.md).
Review briefs for changes under `src/plangraph/keeper/` require the pytest suite under `tests/contract` and a standalone `TESTS:` line reporting the result. The Rust spawner marks an acceptance without that report as `review_tests_unavailable`.
Review/seat routes record each failed, limited or not-served attempt with its reason
and try the next leg in the same run, failing only after route exhaustion. Ordinary
failure diagnostics do not book cooldowns, mark legs down or emit LEG_REFUSED; only
recognized availability/quota evidence does. Review `usage_limit:`/`credit_limit:` labels book only when their payload is recognized quota evidence (for example `error: usage limit reached`/`error: credits exhausted`); a Codex `You've hit your usage limit ... try again at <date>` line books every Codex leg until that time (`limited_until <reset>`); a label plus `task diagnostic` does not book. Writer
generic failures keep their stop rule; cancellation, safety refusals and watchdog
terminals still stop immediately. Safety refusal attempts precede provider-stop classification without overwriting distinct terminal reasons; specific unavailable diagnostics outrank generic provider stops. Provider-stop responses pass through spawner redaction before being added to attempts, including safety refusals. OOM wrapper marker lines (including prefixed telemetry) are not failure reasons. A `plangraph_oom` envelope on stderr is recorded only as an event and removed from the captured stderr, so each failed attempt keeps its own reason and a later attempt's OOM line cannot overwrite it.
Plain stdout, including text saying 429, is never provider evidence; `not_served_on_host` and missing-key skips (`missing_key`) are host configuration facts and are never booked as 429 down windows.
