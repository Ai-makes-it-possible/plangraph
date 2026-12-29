# Batch step runner command

The Linux spawner registers a writer card with `batch_steps` and no supplied
epochs and saves its Keeper admission before starting the writer supervisor.
Registration verifies the card's repository, origin, base and lane on the
calling computer. A card assigned to another computer is refused before dispatch.
The supervisor dispatches the batch runner with the admitted item.
Batch registration requires exactly one item and
refuses any other roster before claiming it. The launcher releases the registered
supervisor through a pipe before the startup cutoff. The daemon resumes a run
from its saved checkpoint independently of that launch pipe.
The [chain workflow](../../skills/phase-batch-orchestration/SKILL.md#run-the-chain)
describes how the launcher calls the runner.

Use the command below to resume a saved, admitted run in the configured state
directory, including before its first saved step if the pinned starter has
exited and its launcher admission and Keeper grant remain valid. A run already
bound to steps can also resume with its verified checkpoint and matching saved
standalone claim. Missing standalone resume evidence is refused before Keeper
is contacted. A fresh
direct call is refused and the run record ends with the reason. Build-drive
admission can report a refusal before launcher admission is checked.
A local `$HOME/.config/plangraph/feeder.off` hold blocks feeder dispatch and
fresh batch registration before it acquires a claim. An admitted run can resume.

```text
pg-spawnd batch-steps --repo DIR --batch-key KEY --item ITEM
    --base SHA --brief FILE --steps FILE --request FILE
```

Use absolute canonical paths, the full lowercase base commit ID and the item
key from admission. The brief must match the request prompt byte for byte.
The supervisor locks the run while it validates the repository, pinned branch,
local host, tool PATH, and checkpoint inputs.

At startup the service finds unfinished local batch runs and restarts their
registered supervisor. The original request and state supply the arguments.
The resumed supervisor uses the local host registry to verify the review
repository and the saved run state to recover the pending landing step.
Checkpoint version 2 stages the exact row bytes before publishing their digest.
The claim watcher uses the steps and brief paths from the admitted checkpoint,
including paths supplied on the command line. Both compare resolved run directories,
validate the same replay inputs, and read the published or staged bytes that match
the checkpoint digest. A restart finishes publishing staged bytes.
The checkpoint must match the run ID and saved inputs. A version 1
checkpoint is refused with its filename and an instruction to start a new
run. The saved files and claim are left in place.

A dispatched review can wait for its saved retry time or deadline. Restart
collects the same review for the saved head while its attempt is pending. An
observed timeout remains a failed attempt after restart and consumes one retry
slot. A part review waits until it can produce a batch vote.

The dispatcher emits one JSON receipt with `batch_key`, `steps`, and `outcome`.
The `queued` outcome names the PR handed to land-queue. The controller's
`landing-queue.json` reports when GitHub accepts that PR into its merge queue.
The controller must be able to read the completed seat cited by the handover.

| Exit | Outcome |
|---|---|
| 0 | `queued` for handover or `waiting` for review admission |
| 2 | Usage, binding, or fresh-start CPU refusal (`cpu_short` or `cpu_load`) |
| 3 | `ci_red` |
| 4 | `failed` |
| 5 | `fix_rounds_exhausted` |
| 6 | `not_saved` or receipt output error |
| 7 | `invalid` |

See the [step actions](batch-step-runner-actions.md) and [land queue](../land-queue.md).
