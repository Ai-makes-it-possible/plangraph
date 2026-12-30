# Named writer allowance retry

A named native Codex write can be parked when the provider ends a started turn
with a usage-limit failure, supplies a usable reset time, and leaves a known
session. The reset and original log evidence belong to that turn. A successful
turn, a refusal, an ordinary crash, and a quota message quoted in model output
give no continuation authority.

The transport reserves the original write before launch. It parks the same run
with the post-turn worktree snapshot and the original model, selection, checkpoint
and claim identity. A later invocation must explicitly request recovery, prove
the same claim is still live, and match the parked snapshot. It can continue at
or after the recorded reset in the same session. The transport durably spends
the single recovery before launching it. A crash after either reservation leaves
the run for reconciliation and keeps its work and evidence intact.

The host stores retry records and private streams in `writer-retries`, beside
`runs` and outside the child's writable roots. A Git config guard must pass
before a turn can park. If mirroring to the run log fails, the host retains
the private stream for reconciliation. Named retry requires a host with
supported directory sync.

## Batch runner handoff

The coordinator needs to wire the named transport at
`native_batch_steps_actions.rs::Actions::write` through the existing turn
bookkeeping in `native_writer_timing.rs::execute_one_turn`. Pass a `NamedTurn` to
`native_writer_session.rs::execute_bound`. Supply a trusted verifier for the
original ordered selection and claim, the exact saved write checkpoint, and a
worktree snapshot that covers HEAD, the index, and the contents and types of
dirty and untracked work. The verifier must confirm the admitted model is still
allowed and verify the original claim epochs without acquiring new ones. The
snapshot runs with the writer worktree locked and may include partial work from
the interrupted turn. Supply the claim, selection, checkpoint, and worktree
snapshot as lowercase SHA-256 digests of their canonical inputs.

The runner needs to leave the write pending while parked, preserve the run and
claims, and request recovery for that same write. The `writer_allowance_parked`
result names the reset epoch from the trusted retry record. On recovery, compare
the parked snapshot where the initial write checks for a clean base checkout.
Apply the usual completion, checks, and publication rules after the continued
turn returns. Use the current native command, preflight, and sandbox for the
saved session.
