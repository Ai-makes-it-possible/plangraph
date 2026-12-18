# Placement

Read before you start a job that needs memory, CPU or disk, and at each oversight beat.

## Contents

- Measure
- Load balancing
- Place
- Spread finding

## Measure

Collect these readings from each host through `pg-spawnd health` or a short remote command.

- available memory: `free -m`, the `available` column;
- swap in use: `free -m`, the swap row; any swap use on a host is a warning;
- load against cores: `uptime` load average divided by `nproc`;
- free disk on the work volume: `df -h <worktrees dir>` against the disk floor in the site file.

Read the numbers the same turn you place; a number from an earlier beat is history.

## Load balancing

Use the controller for reading, planning and editing. Run tests, builds and commands over about
1 GB of memory or one minute of CPU on a connected host in a scratch clone the agent removes.
Use the controller fallback in the operating model only when every connected host is refused.
Place checkout-based seats through the spawner. Give a placement fault to a writer or
fix the authorised host state after backup. Fill the places that remain available.

## Place

- Pick the host with the most available memory that has free disk above its floor and load below
  its core count. The controller is last: it runs the keeper.
- The brief names the host in its "where it runs" field. A brief without it is not sent.
- A job on a connected host works in a scratch clone (`git clone` or a worktree on that host).
  The launcher assigns the per-run `CARGO_TARGET_DIR` and owns its cleanup. Inherit it and
  build one package at a time. Leave the target and its cleanup to the launcher. Remove the
  run's scratch checkout when it reports. Never run in a live checkout.
- Start runs on their assigned host through `tools/plangraph-spawn spawn`. For sessions
  that need a checkout and tests, set the host in their launch configuration.
- Launch coordinator sessions as described in the coordination reference. Keep spawned runs
  and coordinator sessions outside your own session.
- On the controller no in-process Claude subagent runs; the attended session only reads, thinks and edits.

## Spread finding

Compare the hosts each beat. A host with under a quarter of its memory available while another
has more than three quarters free is a finding. File a lesson row whose fix is a change of the
spawner's placement (an item), not a rule you apply by hand each time, and report the numbers
with their time.
