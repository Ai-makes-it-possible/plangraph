# Replay deck

`plangraph-replay` runs landed cards again as two paired arms, to compare a leg,
a prompt, a harness build or a pin, and to catch regressions. It merges and
pushes nothing.

## The deck

`configuration/replay-deck.toml` holds a `revision`, the bound
`max_identical_discordance` fixed before a run, and one `[[row]]` per card:
`id`, `item_key`, `class`, `landed`, `base`, `check`, and `holdout = true` for
the rows kept out of tuning. A held-out command stays outside the repository:
the row names its `heldout_sha256` and the controller reads the command from
`--heldout FILE` (`row_id = "command"`), after the arm has finished.

Before anything starts every row must hold, or the run is refused by row:

- `base` is a parent of `landed`; a merge without `base` is `ambiguous-base`.
- A commit of `base..landed` carries the `Plan-Item` trailer of `item_key`.
- `check` equals `check_cmd` of the item's card in the checkout's `HEAD`.
- A named held-out command is present and has that digest.

## Arms

The arms file holds `[[arm]]` entries with `name`, `leg`, `prompt`,
`harness_build` and `pin`. A launch is identified by the deck revision, the row,
the arm name and these inputs, so changing any of them replays the row.

## Run

```sh
plangraph-replay --arm A --arm B --arms FILE --dry-run
plangraph-replay --canary --state DIR
plangraph-replay --arm A --arm B --arms FILE --state DIR --harness PROGRAM
```

`--deck`, `--repo` and `--heldout` override their defaults. `--canary` runs each
card check on the untouched base, where the landed change is missing: a check
that passes there is listed and fails the command.

Each row and arm gets a detached clone without a remote under
`DIR/checkouts`, removed once the keeper holds the attempt, and a receipt under
`DIR/receipts`. A repeated run resumes from the receipts: it asks for the run of
the launch before it starts one, and publishes an attempt once. The checks run
on the controller as shell commands over code an arm wrote, without a sandbox.

## Harness program

`PROGRAM` adapts the spawner and the replay keeper. It is called with one verb,
JSON on stdin and JSON on stdout:

| Verb | Input | Answer |
|---|---|---|
| `has-card` | `{"key"}` | `true` or `false` |
| `lookup` | `{"launch_id"}` | the run record, or `null` |
| `spawn` | `launch_id`, `item_key`, `base`, `checkout`, `leg`, `prompt`, `harness_build`, `pin`, `check`, `land: false` | the run record |
| `record` | the attempt row | anything, once stored (`record_spawn_attempt`) |

The row is made by `pg-spawnd project-spawn-attempt`; a failed card or held-out
check turns `ok` into `check_fail`. Use a keeper scope of its own, so replay
attempts stay out of production comparisons. No such program is in this
repository yet.

## Result

The command prints pair counts for landed and hold-out rows (both pass, both
fail, only the first, only the second, exact McNemar probability), the
incomplete rows and `accepted`. A run is not accepted with an incomplete row,
or when arms with identical inputs are discordant beyond the bound. It exits 0
when accepted, 1 when not, and 2 when it could not run.

The deck is to be replayed on every change of a leg, a prompt, a harness build
or a pin. Nothing schedules that yet.
