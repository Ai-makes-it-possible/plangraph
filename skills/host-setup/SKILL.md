---
name: host-setup
description: Set up a new Windows (WSL2) or Linux computer as a fleet placement host, register it, test it and take it out again. Use when a new, borrowed or reinstalled machine should take plangraph work, or a registered host must rejoin or leave.
---

# Host setup

Goal: from a bare computer to a registered host that the spawner places work on while it is on,
and stops placing work on when it is off. You run on the new computer. Real names, addresses
and URLs come from the operator's private site sheet or the controller session; never write
them into this repository. Never print or copy a token, key or env file; list names with `ls`.

Every phase: run the check first and skip the phase when it passes; every step can be repeated.
Report each phase with its proof line. A step marked `NOT AUTOMATED YET` is done by hand.
Read `references/windows.md` when the computer runs Windows; `references/linux.md` for every
host (Ubuntu or WSL); `references/register.md` when the software is in place, when the host
disappears, or when it leaves.

## Operator steps

Collect these and ask for them in two blocks, never one by one. Do everything else yourself.

| Block | When | Step |
|---|---|---|
| A | start | Windows: admin PowerShell for features and WSL (windows.md W1), then restart |
| A | start | Linux: a sudo-capable fleet user exists |
| B | after the restart | Ubuntu user name and password (W3) |
| B | | admin PowerShell: keep-alive task, OpenSSH server, firewall limit, power, scanner exclusions (W5 to W8) |
| B | | tailscale sign-in |
| B | | logins: `gh`, `claude`, `codex`, `agy`, `opencode` (linux.md L10) |
| B | | OK for the router to create this host's tokens and for the gateway key to be placed |
| later | only if reported | BIOS virtualization; AppArmor profile for `bwrap`; logon after a reboot |

## Phases

| # | Phase | Check (skip when it passes) | Where | Proof | When it fails |
|---|---|---|---|---|---|
| 1 | WSL, memory limit (Windows) | `wsl -l -v` shows version 2 | windows W1 to W3 | distribution listed, `.wslconfig` present | virtualization off in firmware |
| 2 | Network | `tailscale status` shows the controller | windows W4 (full path there) | `tailscale ip -4` | operator signs in |
| 3 | systemd, keep-alive | `systemctl is-system-running` | windows W5 | `running` or `degraded` | `/etc/wsl.conf`, then `wsl --shutdown` |
| 4 | SSH from the controller | controller runs `ssh -o BatchMode=yes <route> true` | windows W6 | exit 0 | key in the wrong file |
| 5 | Packages and toolchains | versions print | linux L1, L2 | `rustc 1.100.0`, node 22, protoc 29.3 | retry after the apt lock |
| 6 | Agent CLIs | four `--version` calls | linux L3 | versions | `agy` is a hand step |
| 7 | Repositories and folders | `git -C ~/code/plangraph log -1`; `mountpoint` on the work root | linux L4 | head subject, work root is its own filesystem | sign in to GitHub first (block B) |
| 8 | Binaries and Python | `plangraph --version` | linux L5, L6 | version, `python ok` | fewer Cargo jobs |
| 9 | Tokens and configuration | `plangraph keeper --as host-<id> whoami` | linux L7, register R1 to R4 | `role reader` | router mints again under a new name |
| 10 | Release, units, hooks | `host-sync --check-release` | linux L8, L9 | exit 0, timers listed | read the receipt: it names missing inputs |
| 11 | Readiness | `pg-host-readiness` prints `READY` | register R5 | `"ok": true` on the controller | fix the named check |
| 12 | Open for work | `remote_placement: true` | register R5, R6 | a research run recorded on this host | keep it `false`, report the error |

## When the host is switched off

Placement stops by itself after the first missed probe. A run that is in flight is not moved
elsewhere. Before a planned shutdown the controller runs `pg-spawnd worker-maintenance`.
Details in register.md R7; removal in R8.

## Done

The research run of R6 is recorded on the new host, the host card is with the controller, and
the operator has a list of anything still marked `NOT AUTOMATED YET` that applies here.
