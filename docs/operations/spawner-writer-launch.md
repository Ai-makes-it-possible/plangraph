# Launch a writer through the spawner

```sh
plangraph spawn-writer --card card.json --prompt-file brief.txt
```

Use the command from the controller where the host registry enables worker-first
placement. It submits the card and prompt to implement admission and prints the
spawner's receipt. It and the plan-order launchers below start the spawner at
[agent priority](run-priority.md). Set the writer kind on the card. Use `--leg LEG` when an
assignment names a routed leg, and `--wait SECONDS` to wait for the admitted run.

The spawner ranks ready worker hosts by available memory above their floor.
It considers the controller after eligible workers are exhausted. The existing
spawner policy owns repository registration, worker readiness and fallback reasons.
An ambiguous remote acknowledgement keeps its original host and run receipt.

`spawn-writer` and `launch writer` read the env file and hand its `PG_URL` and
`PG_TOKEN_FILE` to the spawner, so the writer's lane guard asks the Keeper this
host is configured with. The token file path is made absolute. A configured
`PG_URL` without `PG_TOKEN_FILE` refuses the launch before anything starts, the
built-in address included; without `PG_URL` nothing is handed on. `launch seat`
reads no env file. A writer placed on another computer is asked there: worker
readiness refuses a computer whose Keeper identity check fails.

## Launch a prepared plan-order part

Run `plangraph launch writer --card FILE --prompt-file FILE` to submit a
prepared writer part. Use `plangraph launch seat` with the same options for
review. The seat card names the source checkout, base and exact head in
`diff_ref`. The launch runs from that checkout, and seat selection excludes
the writer families recorded across the full review range. Both commands
forward the part roster to the spawner. The caller
can supply `--state DIR` and `--parent-session NAME`.

## Writer clone hooks

Every writer launch installs the [managed Git hooks](#managed-git-hooks) for the
worktree it starts in. Git copies that setting into worktrees added from it
later; worktrees that exist already keep their own. `plangraph spawn-writer`, which also serves an attended writer in a
clone that exists, builds `commit-msg` from the host's pinned main checkout
(`hosts.json`, `repos.plangraph.root`) and installs them into the worktree it is
launched from. The native writer installs them into its worktree with the same
function from its host repository. `plangraph land-train push`, `plangraph land-train alpha` and
the native review push refuse a worktree that runs neither the managed hooks nor
the pinned checkout's runnable `tools/hooks`, and print the command that
installs them. A launch or push from a directory where Git fails is refused.
The `commit-msg` build runs under the publication build clock (fifteen minutes without progress, one hour at most), not a fixed limit; a compiler of the same user that writes under the build's target counts as progress.

## Managed Git hooks

The native launcher installs managed hooks into the writer worktree's Git
directory. A hand writer or driver uses `commit-msg --install-managed CHECKOUT`
from the Rust hook build. Launch a hand writer with
`pg-spawnd hand-run --writer-model MODEL -- PROGRAM [ARGS ...]`. A detached hand
writer passes the same declaration before `--unit`. The launcher binds its
declared model and registered run ID to the writer child. Review children clear
inherited writer attribution.

The commit hook writes one final `Writer: MODEL RUN_ID` trailer after validation.
Git's cleanup mode controls which editor comments and scissors markers are
discarded. A managed commit requires a subject. On Linux, the hook checks Git's
invocation to recognize verbose editor previews. If the hook cannot determine
whether Git will cut at an exact scissors line, remove that line or commit in
an editor with `commit.cleanup=scissors`.
Host Git settings supply the author and committer. Drivers making their own
commits supply their explicit trailer.

Before a resumed native turn or a landing push, the launcher refreshes a
valid older hook pair after verifying ownership and protected inputs.
Managed writer, batch and spec branch pushes run the trailer checker, new-code
policy and public scrub from a pinned `origin/main` against the outgoing commit.
The shim verifies the Linux native worker's private policy copy when present.
Otherwise it prepares policy before the bounded check. It passes the Git
remote and original ref records to the existing hook. A refusal names the
failed gate in the originating run or Git output. Retry with updated inputs and
a fresh preparation for the current protected base.

The policy build holds the shared Cargo target lease while it builds the
executable, copies it to private storage and records its digest. It releases
the lease before replay so preflight can acquire the same target exclusively.
The private checkout, executable and record remain available until the push
checks finish.

The protected hook fetches freshness information from the checkout's original
upstream and streams its diagnostics as the checks run.
