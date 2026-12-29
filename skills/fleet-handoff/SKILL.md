---
name: fleet-handoff
description: Use when the context guard prints HANDOFF-NOW or HARD-CAP, or before an L1/L2 session stops. Writes the full handoff file plus the fixed status card next to it, checks the card with handoff-check, then runs the guard's ready step.
---

`handoff-check` is the released program on `PATH`; `host-sync` puts it there. It writes to
`FLEET_WORKLOG` when set and otherwise to `fleet/worklog.jsonl` in the user's state directory.

# Fleet handoff (every L1/L2)

1. Write the full handoff file `handoff-<YYYYMMDD><letter>.md` in the form below; commit and push as your brief says. If the compaction hook names a handoff path, use that file and keep a `### Now` section under `## Do now`.
   At most 100 lines, exactly these headings in this order, an empty section is the line `- none`. It holds state
   only: a rule or a standing order goes into the role's skill, and the handoff names the skill.

```
# Handoff · <role> · <session-name> · <YYYY-MM-DDTHH:MMZ>
## Read first
- <skill and its standing-order file; the branch, when main does not hold it yet>
## Owner orders not yet in the skill
## Do now
1. <step with its exact command> (a recurring wake-up, when the role has one, is step 1)
## Branches
- main <sha> CI <run id, state>
- main queue PR#<n> <head sha> <state> CI <run id, state>
## Writers
- <batch> <run id> <host> <state> <next step>
## Reviews
- <batch> <run id> <seat> <verdict or running> <next step>
## Open for the owner
- <question> | default <x>
## Traps
```

   `## Branches` records main and its pull requests. See `skills/attended-implementer/references/operating-model.md`,
   "Integration and landing".
2. Write the card next to it as `<handoff stem>.card.md`: at most 40 lines, these 8 headings in this order, an empty section is the single line `- none`. Role is `L1` or `L2`.

```
# <role> card · <session-name> · <YYYY-MM-DDTHH:MMZ>
## Goal
## Keeper
- claimed: KEY (state, since HH:MMZ), ...
- ready next: KEY, KEY
## Done
- <MM-DDTHH:MMZ> <KEY|D-nnnn> <sha|PR#n> <evidence: CI run id / test / verdict>
## In flight
- <KEY> <run or session id> since <HH:MMZ> next check <HH:MMZ>
## Planned
1. <KEY> <why now>
## Open
- <Q-id|D-id|BLOCKED> <what> | default <x> | deadline <ts>
## Traps
## Drill-down
```

`## Done` lists everything finished since your previous card: one line each, UTC stamp, id, evidence. Write `-` for the sha only when nothing was committed.
`## Traps` records a capacity limit with its measured cause and the keeper item that fixes it.

3. Run `handoff-check <card> --log`. On exit 1 it prints one reason per line: fix the card and rerun until it exits 0 (exit 2 is a wrong call). `--log` adds the new Done lines to the worklog, each once. `coverage unknown:` on stderr names a child on a host that could not be asked.
4. Run `python3 <absolute-guard-path> ready <handoff-path>`: copy it from the message on the HANDOFF-NOW or HARD-CAP line. If it shows `<handoff-path>`, replace that placeholder with the quoted path of the handoff you just wrote. Never run the hook wrapper (`ctx_guard_session.py`) for `ready`. The guard exits 0 after writing the marker. If it returns another exit code, fix what it reports and rerun. The watchdog relaunches you from a fresh handoff plus card and alerts routing when a session at its cap has no marker.
5. Close out as your brief says (for example CARD-READY or RECYCLE-READY with the paths) and stop. Start no new work.

The successor's brief (the launch prompt) is the same text every time; only the bracketed parts change:

```
Restart from handoff <path>. Run `resume-digest` first.
Role: <role>, successor of <session>. Skill: <skill path>.
Model: <model>. Effort: <effort>. Caps: handoff <n>, hard <n>.
Read the skill and its standing-order file, then the handoff in full, and work its "Do now" in order.
Never stop or wait for a question: list it in the summary and go on.
Owner orders not yet in the skill: <none, or one line each>.
```

After a restart, run `resume-digest` first: it prints your card, keeper rows, live runs, git state and inbox on one page; read the full handoff only if that page is not enough.
