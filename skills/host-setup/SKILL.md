---
name: host-setup
description: Set up a new Windows (WSL2) or Linux computer as a fleet placement host, register it, test it and take it out again. Use when a new, borrowed or reinstalled machine should take plangraph work, or a registered host must rejoin or leave.
---

# Host setup

Goal: from a bare computer to a registered host that the spawner places work on while it is on,
and stops placing work on when it is off. You run on the new computer. Real names, addresses
and URLs come from the operator's private site sheet or the controller session; never write
them into this repository. Never print or copy a token, key or env file; list names with `ls`.

Every phase: run the check first and skip the phase only when it passes; no answer or an unclear one is not a pass.
Every step can be repeated. Report each phase with its proof line. A step marked `NOT AUTOMATED YET` is done by hand:
keep a copy of a file before you change it, and write it in place, so links, owner and mode stay.
Read `references/windows.md` when the computer runs Windows; `references/linux.md` for every
host (Ubuntu or WSL); `references/register.md` when the software is in place, when the host
disappears, or when it leaves.
On a computer with several administrators or other users (class `restricted`) also read the
section "Shared machine" in `references/windows.md` first: its rules win.

## Operator steps

Collect these and ask for them in two blocks, never one by one. Do everything else yourself. An
admin PowerShell must run as the owner's normal account (windows.md, top).

| Block | When | Step |
|---|---|---|
| A | start | Windows: admin PowerShell for features and WSL (windows.md W1); restart after its check for other signed-in users |
| A | start | Linux: a sudo-capable fleet user exists |
| B | after the restart | Ubuntu user name and password (W3) |
| B | | admin PowerShell: WSL priority task and work disk (W2b, W3b), boot keep-alive task, OpenSSH server, firewall limit, power (W5 to W7); scanner exclusions only with the owner's yes (W8) |
| B | | tailscale sign-in |
| B | | logins inside Ubuntu, not in the Windows session: `codex login` (phase 6b), `claude`, `agy`, `opencode` (linux.md L10), `gh` (L4) |
| B | | OK for the router to create this host's tokens and for the gateway key to be placed |
| later | only if reported | BIOS virtualization; AppArmor profile for `bwrap`; logon after a reboot |

## Phases

| # | Phase | Check (skip when it passes) | Where | Proof | When it fails |
|---|---|---|---|---|---|
| 1 | WSL, limits and low priority (Windows) | `wsl -l -v` shows version 2, and the W2 and W2b read-backs print this class's values | windows W1 to W3 | distribution listed, `.wslconfig` present with limits for the class, `(Get-Process vmmemWSL).PriorityClass` prints `Idle` | virtualization off in firmware |
| 2 | Network | `tailscale status` shows the controller | windows W4; linux L1b | `tailscale ip -4` | operator signs in |
| 3 | systemd (WSL) | `systemctl is-system-running` | windows W5 | `running` or `degraded` | `/etc/wsl.conf`, then `wsl --shutdown` |
| 3b | Keep-alive task (WSL), even when systemd already runs | the three W5 read-backs; a task that only runs may be the old form | windows W5 | `S4U`, boot trigger, `Running` | register the task as the owner's account |
| 4 | SSH from the controller | controller runs, Windows: `ssh -o BatchMode=yes <route> "wsl.exe -d Ubuntu-24.04 --exec id -un"`; native Ubuntu: `ssh -o BatchMode=yes <route> true`; shared Windows machine, neither: the way into WSL is rule 7 of the section "Shared machine" | windows W6; native linux L1b; shared: windows rule 7 | Windows: prints `<fleet-user>`; native or rule 7: exit 0 | host key not recorded, or wrong account |
| 5 | Packages and toolchains | the L1 and L2 checks pass | linux L1, L2 | `rustc 1.100.0`, stable Cargo, node 22, `uv`, protoc 29.3 | retry after the apt lock |
| 6 | Agent CLIs | all four `--version` calls print | linux L3 | versions | `agy` is a hand step |
| 6b | Codex and agent logins, inside Ubuntu (also under WSL); required before phase 11 | all four: `claude auth status`; `codex login status`; `agy -p "reply ok"` answers; `opencode auth list` names the providers of the fleet routes | linux L10 | the four results | operator runs the L10 line of each failed check; a login in the Windows session does not count |
| 7 | GitHub sign-in, repositories, work disk (WSL: W3b first, or the L4 image) | the L4 check: signed in, both repositories, work disk mounted and writable | linux L4 | head subject, work root has its own device number | operator completes the sign-in |
| 8 | Binaries and Python | the L5 and L6 checks | linux L5, L6 | version, `spawner sources ok` | fewer Cargo jobs |
| 9 | Tokens and configuration | `env -i HOME="$HOME" PATH="$PATH" bash -c '. ~/.config/plangraph/plangraph.env && plangraph keeper --as host-<id> whoami'` shows the whole fields `\| role reader \| projects - \|`; the same with `set -a && . ~/.config/plangraph/plangraph.env && cd ~/code/plangraph && PYTHONPATH=src /usr/bin/python3 -m plangraph.keeper.cli whoami` in the quotes shows `\| role spawner \| projects plangraph \|`; `plangraph env check` reports nothing missing; the L7 proof line (native or over Ubuntu) | linux L7, register R1 to R4 | both lines, under any name | router mints again under a new name |
| 10 | Release, units, hooks | all of: `systemctl --user is-enabled pg-disk-hygiene.timer` and `is-active` print `enabled`, `active`; `awk -F'=@?' -v t="$(stat -c %Y ~/.local/bin/pg-disk-hygiene)" '$1=="Result"{r=$2} $1=="ExecMainStartTimestamp"{s=$2} $1=="ExecMainExitTimestamp"{e=$2} END{exit !(r=="success" && s+0>t+0 && e+0>=s+0)}' <(systemctl --user show --timestamp=unix -p Result -p ExecMainStartTimestamp -p ExecMainExitTimestamp pg-disk-hygiene.service)` exits 0: one answer of systemd shows a run that succeeded and that started after this release was put in place (else the phase is not done: wait for the next pass of the timer, within 30 minutes); `plangraph host-sync --check-release "$HOME/code/plangraph" --current` exits 0; `systemctl --user is-enabled plangraph-host-sync.timer` and `is-active` print `enabled`, `active`; `git config user.email` prints the fleet address; `git -C ~/code/plangraph config core.hooksPath` prints `tools/hooks`, with `test -x ~/code/plangraph/tools/hooks/commit-msg` and `test -x ~/.local/share/plangraph/hooks/pg-hook` both passing; under WSL `systemctl is-enabled pg-wsl-cache-guard.timer` and `is-active` print `enabled`, `active`, unless the L8 guard install printed `SKIP`; on every host `loginctl show-user "$USER" -p Linger` prints `Linger=yes` | linux L8, L9 | those results | read the receipt: it names missing inputs |
| 11 | Readiness | `pg-host-readiness` prints `READY` | register R5 | `"ok": true` on the controller | fix the named check |
| 12 | Open for work | `remote_placement: true` in both `hosts.json` files; `genconfig check` passes; `host_ready --json` prints `"ok": true` | register R5, R6 | a research run recorded on this host | keep it `false`, report the error |

## When the host is switched off

Placement stops by itself after the first missed probe. A run that is in flight is not moved
elsewhere. Before a planned shutdown the controller runs `pg-spawnd worker-maintenance`.
Details in register.md R7; removal in R8.

## Done

The research run of R6 is recorded on the new host, the host card is with the controller, and
the operator has a list of anything still marked `NOT AUTOMATED YET` that applies here.
