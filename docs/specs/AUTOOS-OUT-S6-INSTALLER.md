# AUTOOS-OUT-S6-INSTALLER

Outcome. The owner starts one script on a new Windows or Ubuntu computer, answers one question block and one admin prompt, signs in once, and gets a host that is ready to be opened for work and stays usable while it works.

- plan_source. Keeper items plangraph:AUTOOS-OUT-S6-INSTALLER and plangraph:HOST-REJOIN-ONBOARDING as supplied with the brief SHA-256 cfc69a5e1a50cf3ae0a4a891bd58dc61b9e2c857c06a9289c9a339b80ced1663 ; field notes of one Windows setup SHA-256 0601bd75782fddcd5b2816c48f0cb2e82673b246cf58fab41df31e658ea3628c
- base commit. 0ca8eba8792833cd10c9e0c79e52055b7165297e
- card SHA-256. 221b12cd55a98aa5fcf5fedd4d0edc721464b84080e7e5640dcb1fc6fd7206d1
- tree SHA-256. e860edc4507e7473470803f99f30806af138a3cdbbb76af82028105877939c11
- evidence_after_deploy. The host log of one real Windows computer from first start to readiness, including one real restart and ten minutes with the remote desktop closed, and of one bare Ubuntu computer. Each needs the owner's GO.

## Dispatch prerequisites

- Held at dispatch false

## Objective

One PowerShell file and one shell file prepare a computer far enough to build the Rust CLI. `plangraph host-setup` does everything after that. A second start changes nothing that is already right. This spec is shared with HOST-REJOIN-ONBOARDING: the same command answers "is this host current", so the rejoin gate adds no second set of checks.

## Decision sources

- Brief of the owner: one script with a single admin prompt; git, WSL, the Claude CLI inside WSL and usable drives are set up; every run has low priority so the computer stays usable.
- D-7489 grants exactly two script files, together at most 400 lines. The decision text is not in this repository; the brief is the source.
- D-5847 and D-7207: all other code is Rust with Rust tests. No Python is added or changed.
- The field notes are the proven source for the Windows and WSL behaviour. `skills/host-setup/` is the manual procedure the steps are taken from.
- This spec replaces the earlier spec of this key (a `plangraph install` package installer behind `deploy/bootstrap.*`). Kept from it: explicit consent, bounded HTTPS-only downloads to private temporary files, no streamed script, stop on a failed verification. `deploy/bootstrap.sh` and `deploy/bootstrap.ps1` stay unchanged.

## Decisions

- The closed phase branch of PR #868 contributes nothing: no ref or object of its installer is in this repository and `rust/plangraph-cli/src/install.rs` does not exist at the base. The slice A pull request closes its four findings (haiku 5; MiMo Pro 4, 6, 7) as "the named code is not taken over". A finding body supplied later that names a behaviour of this design becomes an assertion in the tests.
- D-7489 is recorded as an operator decision. Slice A adds `D-7489 | OPERATOR` to `tools/new_code_decisions_index.txt`; the review checks it against the decision ledger. `rust/pg-policy/src/lib.rs::check` reads the index from the base commit, so slice E starts from main after slice A merged.
- The Windows work disk is a loop image inside the distribution, so no admin step follows the restart.
- An existing Windows partition with a file system is used as it is and never offered for formatting.
- Git for Windows, Windows Tailscale and a Windows SSH server are not installed; all work runs in Ubuntu.
- `agy` and `muse` are hand steps until an installer is recorded.
- A PowerShell test without an interpreter outside CI prints `skipped: no PowerShell`; with `CI` set it fails.
- Root never verifies or runs what the fleet user built: it builds its own copy. The shell file never elevates itself. Both replace guarded handoffs with fewer steps.

## State and ownership

### Who does what

- Owner: the question block, the one admin prompt, the typed yes for a restart and for a Windows disk format, the sign-ins, the decision whether other administrators are trusted, and the consent for the Linux firewall, scanner exclusions and tailnet firewall rules.
- Controller: the site sheet, the public key of the controller, token files, gateway files, the registry entry, the placement policy and opening the host.
- The installer: everything else. It never creates, reads, prints or passes a token or key value.

### Privileged handoffs

Admin and root run only bytes that the unelevated Windows account and the fleet user cannot replace.

- Windows: the SHA-256 of both script files and the site sheet is computed before the question block. The one elevated process is `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe -NoProfile -NonInteractive -EncodedCommand`. Its command reads each file once, compares the hash, and runs or writes those same bytes. It writes the three files and `answers.json` into `%ProgramData%\plangraph\host-setup`, writable only by Administrators and SYSTEM, readable by Users, without inherited rights; an existing folder with another owner, or a reparse point, stops the run. It writes nowhere under a path the user can change. `-Resume`, the shell file that WSL root runs, the site sheet and the answers are all read from that folder.
- Linux: root clones the public code repository (`--repo`, HTTPS) into the root-owned `/var/lib/plangraph/host-setup/src` (L4), builds there with a root-owned Rust toolchain, installs `/usr/local/lib/plangraph/plangraph` and `/usr/local/bin/pg-spawnd` (the path `rust/plangraph-cli/src/host_sync_wsl.rs::check_root_binary` requires), and runs only those. Every read or write under the fleet user's home, and every program the fleet user built, runs as that user through `runuser`.
- The owner starts the shell file with `sudo` from a copy the fleet user cannot write, such as the owner's own download, never from the fleet user's checkout.
- Limit: under WSL, interop lets any Linux user reach the Windows account and with it `wsl -u root`. This spec does not isolate the fleet user from the Windows owner there.

### Command

`plangraph host-setup plan|check|apply|card --host ID [--user NAME] [--class worker|restricted] [--site FILE] [--repo URL] [--work-root PATH] [--only STEP,...] [--json] [--yes] [--vendor-installers] [--shared] [--trusted-admins] [--firewall] [--image-gb N] [--memory-gb N] [--opened]`

- `--host` is required on every call. `plan` lists every step with its state and undo text. `check` observes. Neither changes a persistent file, and both run without root; a step whose observation needs root (`ssh`, `packet-rules`) then reports `wait root`.
- `apply` needs `--yes`. A selected step that needs root refuses before any change when the process is not root.
- `card` prints the host card of `skills/host-setup/references/register.md` R1 with the public host key fingerprint and the controller registry entry of R3 with `remote_placement` false.
- `--user` defaults to the current user when that user is not root and is required for root. `--work-root` defaults to `/mnt/plangraph-work`.
- `--shared` says other people use or administer the computer. On bare Ubuntu the command also treats the host as shared when the `sudo` group holds, as a member or by primary group, an account other than the one that ran `sudo`.
- `plan` exits 0 once it has listed the steps, whatever their state.
- Exit codes: 0 all done (`plan`: listed); 1 `check` found something missing; 2 refused, invalid or failed; 3 only waits remain (owner or controller).

### Saved values

A root `apply` writes `/etc/plangraph/host-setup.toml` (root-owned, 0644) before its first step: the site sheet values and the non-secret answers (`host`, `user`, `class`, `repo`, `work_root`, `shared`, `trusted_admins`, `firewall`, `vendor_installers`, `memory_gb`). Every answer that a later check compares against is in this list. `work_root` is saved only when the caller named it. Later runs use the values as defaults; an absent key counts as not given, an unchanged file is not written again, and only an absent file counts as none saved. A yes/no flag once saved stays saved when a later run omits it, with one exception: a run that gives `--shared` records `trusted_admins` exactly as given, so a `no` withdraws it. Another `--host` than the saved one exits 2. A run without root never writes the file. A root `apply` adds search permission for all users (`o+x`, not listing) to `/etc/plangraph` when another installer created it closed (mode 0700), so that `check` without root reaches the saved values and the guard environment file.

A host set up by hand has no saved values. `apply` exits 2 when nothing is saved, no `--work-root` is given and the target user's `~/.config/plangraph/plangraph.env` already exists: such a host names the work root it uses, so that no second work disk is made.

### Step contract

Each step has an id, a scope (root or user), the steps it needs, `check` (done, missing, wait with a reason, or skip when it does not apply), `apply` and an undo text. `check` compares the whole wanted state, not one part of it, or its row says what it does not see: a unit's content, enabled and active; a task's action, principal, triggers and enabled state. `apply` runs check first, skips a done step, applies, then checks again. A failed command or a failed second check stops the run with exit 2. Where the kernel or a running service holds its own copy of what a step wrote (the slice weights, the packet rules, the `sshd` listening address, the `spawnd` unit), done also needs that copy to match, so a run interrupted before the reload is not done. A wait does not stop independent steps. In `plan` and `check` an observation that cannot run, or that this user may not read, reports `missing` with the reason, never done.

Every user-scope command gets `HOME`, `PATH` (`~/.local/bin`, `~/.cargo/bin` and `~/.opencode/bin` first), `PG_URL` and `XDG_RUNTIME_DIR` (`/run/user/<uid>` when unset) as `rust/plangraph-cli/src/env.rs::load` reads them from the target user's `~/.config/plangraph/plangraph.env`, and no other value of that file; a `PG_URL` with a user part, a query, a fragment, a blank or a control character is refused, as is every address that becomes an argument; a path may hold whatever a URL path allows. A later slice adds a name only when its step uses it. A check over SSH or `wsl.exe` reads no profile, so it must not depend on one.

Needs gate `apply` only: before a step is applied, each needed step is checked, whether it is selected or not, and an unselected one is never applied; an unmet need makes the step report `wait <step>`. `plan` and `check` judge every selected step by its own observation and do not evaluate needs.

Needs: `toolchains` and `repos` need `packages`; `binaries` and `python` need `toolchains` and `repos`; `config` needs `binaries`; `tokens` needs `config`; `data-repo` needs `github`; `ssh` needs `tailscale`; `packet-rules` needs `ssh`; `release` needs `tokens`, `binaries` and `workdisk`; `wsl-guard`, `spawnd` and `hooks` need `release`; `readiness` needs those three and the sign-ins; `open` needs `readiness`.

Only `apply` logs: one line `<UTC time> <step> <ok|changed|wait|skip|fail> <detail>` for each step it evaluates; steps after a failure get none. The detail holds only fixed words and non-secret values; command output is never copied into it. Before a change `apply` writes a line `<UTC time> <step> undo <previous value>`, so the undo can restore it; of a drop-in it names the file and only the settings the installer writes. A probe that was killed or gave no answer fails the step. The Linux log is `/var/log/plangraph/host-setup.log` (root-owned, 0600); a user-scope run without root logs to `~/.local/state/plangraph/host-setup.log`. On Windows the owner reads one log, `%LOCALAPPDATA%\plangraph\host-setup.log`: the unelevated script writes it and appends the new lines of the elevated log in the `%ProgramData%` folder and of the Linux log after each part ends.

Undo is printed by `plan` and documented; it is not automated. No undo deletes a work image, a checkout, a clone or a distribution.

### Low priority

On Windows the whole WSL virtual machine runs at priority `Idle`, so every run, build and setup step yields to the owner's programs. The task repeats every minute, so a restarted WSL runs at normal priority for at most about one minute. Inside Ubuntu the shell file runs at niceness 10 and every build at niceness 15 with idle-leaning I/O. On native Ubuntu the user slice weights make the fleet user yield to other users' sessions, not to system services; niceness per run stays with item HOST-RESOURCE-LIMITS. The `pg-spawnd` unit keeps normal niceness, as the guide says.

### Site sheet

A TOML file without secrets, unknown keys refused: `keeper_url`, `controller_public_key` (starts with `ssh-` or `ecdsa-`), `commit_name`, `commit_email`, `data_repo` (owner/name), and optional `controller_lan` (CIDR), `controller_tailnet` (address), `opencode_providers` (names). A step whose value is absent reports `wait site sheet`.

### Windows order (`deploy/host-setup.ps1`, at most 270 lines, ASCII only)

1. Check without admin rights and without changes: Windows build at least 22000; firmware virtualization on; the current account is an administrator (otherwise the prompt would ask for another account and tasks would land on it: stop); fixed drives with media type, free space and file system; raw disks with their `UniqueId` and serial number; an existing `Ubuntu-24.04` with its folder and that folder's rights; other signed-in users (`quser`; where the command is absent the list is unknown and the question block asks whether others use the computer) and other administrator accounts; way back in (remote session or not; Windows Tailscale absent, unattended or only after sign-in; unknown counts as none).
2. One question block: host id, drive, memory limit, options (processor count or `all`, Linux user name, repository URL, work root, site sheet, vendor installers, Linux firewall, firewall rules for the owner's tailnet, scanner exclusions; on a shared computer: trust the other administrators with sign-ins and keys). Defaults follow `skills/host-setup/references/windows.md`: class worker takes all but 2 processors and all but 8 GB (16 GB from 64 GB up); restricted takes half; shared takes a third. Drive: the SSD with at least 100 GB free and the most free space, otherwise the most free space; a shared computer does not use C. Other users or administrators make the computer shared and the class restricted. A shared computer passes `--shared`, and `--trusted-admins` only after a yes. `--work-root` is passed only when the owner typed one.
3. Show the plan with each undo and ask for `yes`.
4. When an admin step is missing, including a copy in the `%ProgramData%` folder that differs from the files or answers of this run, start the one elevated process of "Privileged handoffs". An admin step whose state the unelevated session cannot read counts as missing; the elevated part compares it again and changes nothing that is already right. Every value passes a fixed pattern before it enters the command. The elevated part sets `PATH` and `PSModulePath` to system folders only and stops when its account SID differs from the SID that was passed in.
5. Restart. The elevated part records a needed restart in the `%ProgramData%` folder together with the current boot time; the restart is pending only while that boot time is still the current one, so a record from an earlier boot is ignored. A computer that is not shared restarts only after the owner types `yes`; the prompt repeats the way-back-in result. A shared computer is never restarted by the script. Without a restart now the script prints `RESTART NEEDED` and ends. A current-user `RunOnce` value starts the `%ProgramData%` copy with `-NoProfile ... -Resume` at the next sign-in (its command stays under the 260 character limit).
6. With no restart pending, the same run continues by starting the `%ProgramData%` copy with `-Resume`. `-Resume` never elevates. It writes `.wslconfig`, installs the distribution, runs the shell file as root, starts the boot task and verifies the priority. A missing admin step is reported; the owner starts the script again.

A task action and the target of the elevation name their program by full path under `%SystemRoot%`. Inside the elevated part and `-Resume`, programs are called by name with `PATH` set to system folders only, so a test function can stand in for each. Every PowerShell launch has `-NoProfile`.

| Step | Checks | Changes | Undo | Test | Owner |
| --- | --- | --- | --- | --- | --- |
| W1 preflight | listed in 1 | nothing | none | X19 | none |
| W2 questions and plan | values match patterns | nothing before `yes` | none | X19 | answers, `yes` |
| W3 elevate | some admin step is missing; file hashes; folder owner and rights | one elevated process; the protected folder | delete the folder | X20 | admin prompt |
| W4 raw disk | the disk with the consented `UniqueId`, serial number and size; raw, or left partial by this installer (below); no volume with a file system | GPT, one NTFS partition | not undone, the disk held nothing Windows could read | X22 | types `yes format disk N` |
| W5 WSL features | `wsl --status`; feature state when elevated | `dism` both features with `/norestart` (3010 means restart needed), `wsl --install --no-distribution` | `dism /disable-feature`, restart | X21 | none |
| W6 power | current AC sleep, hibernate and lid values | AC sleep and hibernate 0, lid action none | restore the values in the log | X21 | yes on a shared computer |
| W7 low priority | task action, SYSTEM principal, both triggers, enabled | task `plangraph-wsl-low-priority`: SYSTEM, at startup and every minute, sets `vmmemWSL` to `Idle` | `Unregister-ScheduledTask` | X21 | none |
| W8 start at boot | task action, S4U principal of the owner, both triggers, one instance, enabled | task `plangraph-wsl-boot`: S4U logon (no stored password), at startup and every 5 minutes, `conhost.exe --headless wsl.exe -d Ubuntu-24.04 --exec sleep infinity` | `Unregister-ScheduledTask` | X21 | none |
| W9 tailnet for the owner only | option chosen; both rules exist, enabled, outbound, block | two outbound block rules for other users, group `Tailscale owner only` | `Remove-NetFirewallRule -Group` | X21 | option |
| W10 scanner exclusions | option chosen; path already excluded | exclude the distribution folder and the WSL processes | `Remove-MpPreference` | X21 | option, default no |
| W11 resume and restart | restart record of the current boot; shared or not | `RunOnce` value; restart only when not shared and after `yes` | delete the value | X23 | types `yes`, or restarts a shared computer |
| W12 limits | every `.wslconfig` key that W12 sets | back up once, set `memory`, `processors`, `swap`, `autoMemoryReclaim`, `sparseVhd`, keep other keys; `wsl --shutdown` | restore the backup | X24 | none |
| W13 distribution | `Ubuntu-24.04` listed; its folder (`BasePath`) and rights | install with `wsl --install -d Ubuntu-24.04 --location <drive>:\wsl\Ubuntu-24.04 --no-launch` into a folder for owner, system and administrators only; wrong rights on an existing folder are repaired | none; the distribution stays | X24 | none |
| W14 inside Ubuntu | shell file exit code | `wsl -d Ubuntu-24.04 -u root --exec sh` with the shell file, site sheet and answers of the `%ProgramData%` folder; exit 10 means `wsl --shutdown` and one more run; a second 10 is a failure | per step below | X24 | sign-ins |
| W15 running and priority | boot task runs; `vmmemWSL` base priority 4 or `unknown` | start the boot task | stop the task | X23 | none |

W4 binds consent to the disk's identity. A disk that reports no `UniqueId` or no serial number is listed and never formatted. The elevated part selects the disk by `UniqueId`, compares serial number and size, and formats that object, not a disk number. Before `Initialize-Disk` it records the `UniqueId` in the `%ProgramData%` folder and removes the record after the format. A disk named by that record that has no volume with a file system is this installer's partial work: the next run shows it again, asks for the phrase again and finishes it. X22 interrupts after initialization and after partitioning.

An existing distribution on C: of a shared computer makes W13 report `wait owner decision` and stops before W14; the owner moves it as rule 4 of "Shared machine" in `skills/host-setup/references/windows.md` says. On a computer that is not shared its drive is accepted and reported.

Windows drives with a file system are never formatted; no code path does it.

### Shell order (`deploy/host-setup.sh`, at most 130 lines)

The arguments are `--repo URL` and the `host-setup` flags. A start without root prints the `sudo` command to run and exits 2: one password prompt, and the script has no elevation of its own. It sets `umask 022`, `renice --priority 10 -p $$` and a system-only `PATH` for itself. `--root DIR` exists for tests: it puts `DIR` before every absolute path the script reads, writes or runs and puts `DIR/bin` first on that `PATH`, so the fakes are found after the path is reset. It is not handed to the Rust command, and the PowerShell file never passes it.

| Step | Checks | Changes | Undo | Test | Owner |
| --- | --- | --- | --- | --- | --- |
| L1 entry | root; Ubuntu 24.04 or 26.04; argument patterns | nothing | none | X17 | `sudo` password |
| L2 user | `id NAME`; `/etc/wsl.conf`; under WSL systemd is running (its runtime directory exists) | `useradd -m -s /bin/bash` (no password, no sudo rule); under WSL `[boot] systemd=true` and `[user] default=NAME`; exit 10 when `wsl.conf` changed or systemd is not running yet | `userdel` by hand; restore `wsl.conf` | X16 | none |
| L3 build packages | `dpkg-query`, as in the `packages` step | apt: git curl ca-certificates build-essential clang pkg-config libssl-dev | `apt-get remove` by hand | X17 | none |
| L4 root checkout and Rust | checkout at the default tip; `rustc` of the pin | `git clone` into `src.new` (a left-over one is removed first) and rename it to `src` when complete; an existing `src` takes `git fetch origin`, then `git switch --discard-changes -C <default> <tip>`; rustup fetched with `curl --proto =https --proto-redir =https --max-time --max-filesize` into a private file (needs `--vendor-installers`; without it the run ends here with exit 3) | delete the root folder | X17 | none |
| L5 build and hand over | both installed binaries exist and `/var/lib/plangraph/host-setup/built-head` equals the checkout's HEAD | `nice -n $((15 - $(nice))) ionice -c 2 -n 7 cargo build --locked --release` of `plangraph` and `pg-spawnd`, install both, then write `built-head`. Built now or earlier, it then runs `plan`, asks `yes` unless `--yes` and runs `apply --yes` | delete the binaries | X17 | `yes` |

### `plangraph host-setup` steps, in order

| Step | Checks | Changes | Undo | Test | Owner or controller |
| --- | --- | --- | --- | --- | --- |
| priority | umask line first; slice drop-in keys (`MemoryHigh` only when `memory_gb` is saved or given) | `umask 022` first in both profiles (no other step or script edits profiles for it); `user-<uid>.slice` drop-in with `CPUWeight=20`, `IOWeight=20`, and `MemoryHigh` from `--memory-gb` on native Ubuntu | remove the line and drop-in | X4 | none |
| packages | `dpkg-query -W -f='${db:Status-Status}'` prints `installed` for each name; a removed package with leftover configuration is missing | apt: gh jq ripgrep bubblewrap python3 python3-dev python3-venv unzip xz-utils openssh-client ufw | by hand | X2 | none |
| workdisk | a usable work root by the check of the release build target, whole and for the fleet user (`cargo_build_target::verify` with its write checks: a mount point on its own device, writable, a safe `cargo-target` layout); a mount list that cannot be read is `missing`. A file system not of this installer has 20 GiB free, counted in bytes. The installer's image: mounted, with the recorded UUID; an image without a record is used as it is only when `--work-root` names that folder. The image's `fstab` row and its mount carry `discard`, else `missing` with the row and the command. In all cases the `plangraph` folders of `references/linux.md` L4 belong to the fleet user; a folder of somebody else is named and refused. Refused, with nothing mounted or changed: a folder that is no mount point, files where something would be mounted over them (checked again right before the mount), a mounted source other than the one of the `fstab` row (for a loop device its backing file counts, for Btrfs the subvolume is cut off), an `fstab` row whose mount point contains `..`. A source is shown only when it cannot carry a login | where nothing is there: a sparse ext4 image as `references/linux.md` L4, formatted under a temporary name (its root owned by the fleet user) and renamed when complete, its UUID read once, recorded in `<image>.uuid` and checked before every use: size `--image-gb` (Windows: 80 percent of the drive's free space, at most 400 on a shared computer), else free space less 20 percent; stops below 40 GiB; then its `fstab` row (`loop,nofail,discard`) and the mount. Else only the missing folders, made as the fleet user, and `discard` added to the image's own row and mount. No device is formatted or named | unmount, remove the fstab row; image and data stay | X5 | none |
| trim | skip outside WSL; both drop-ins hold the wanted text, systemd has loaded them, `fstrim.timer` enabled and active with the daily schedule loaded | Ubuntu's units skip themselves in WSL (`ConditionVirtualization`): drop-ins for `fstrim.timer` (daily) and `fstrim.service` clear the condition; reload, enable, restart the timer | remove the drop-ins, reload | X5 | none |
| linger | `loginctl show-user NAME -p Linger` prints `Linger=yes`; any other answer, an error included, is missing | `loginctl enable-linger` | `disable-linger` | X2 | none |
| toolchains | versions | stable Rust and the pin; Node 22 verified against its SHASUMS256; protoc 29.3 with a pinned SHA-256; uv; PATH lines | remove the installed folders | X9 | consent for vendor installers |
| agent-clis | `claude`, `codex`, `opencode` versions; Codex config | Claude Code (vendor installer), `@openai/codex@0.177.4` through npm, OpenCode (vendor installer), Codex trust config only when no file exists | remove the binaries | X9 | consent |
| repos | every checkout of this host's `hosts.json` entry (before that file exists: `~/code/plangraph`) is on the default branch, clean as defined below and equal to the default tip read with `git ls-remote --symref --exit-code origin HEAD` | clone a missing checkout into `<path>.host-setup-new` (a left-over one is removed first) and rename it when complete; otherwise save and move as below | switch to the saved branch | X12 | none |
| binaries | each binary runs; this sees presence, not age: `release` judges currency, as `deploy/manifest.toml` lists all five | build `plangraph`, `host-sync`, `pg-spawnd`, `plangraph-spawn`, `pg-host-readiness`, jobs at most half the memory in GB, niced; `plangraph setup apply --component sccache` | delete the binaries | X25 | none |
| python | `import pytest, xdist` in `.venv` and `.venv/.requirements-sha256` equals the hash of the checkout's `requirements-ci.txt` | `uv venv`, `requirements-ci.txt` with `--require-hashes`, then write the hash | delete `.venv` | X25 | none |
| tailscale | `tailscale status` | install, enable `tailscaled`, `tailscale up --hostname ID` | `tailscale logout` | X7 | signs in |
| github | `gh auth status`; `git config --get-urlmatch credential.helper https://github.com` ends in `gh auth git-credential` | `gh auth login --web` only when not signed in; `gh auth setup-git` whenever the helper is missing | `gh auth logout` | X7 | signs in |
| codex-login | `codex login status` | `codex login --device-auth` | `codex logout` | X7 | signs in |
| claude-login | `claude auth status` | `claude auth login` | `claude auth logout` | X7 | signs in |
| opencode-login | `opencode auth list` names the providers of the site sheet | `opencode auth login` | `opencode auth logout` | X7 | signs in |
| data-repo | a Git checkout whose origin names `data_repo` | `gh repo clone` of `data_repo`, through a `.host-setup-new` folder as `repos` does; another folder in its place waits | none; the clone stays | X7 | none |
| ssh | `sshd -T` values, `listenaddress` equal to the current `tailscale ip -4`; `ufw` active with the rule; `ssh` or `ssh.socket` enabled and active. A step already done stays done without `--firewall` | only with `--firewall`, the owner's approval to enable `ufw`, which denies all other incoming connections (without it the step reports `wait owner decision`): `references/linux.md` L1b order (firewall, mask, install, `sshd -t`, unmask) plus `PermitRootLogin no`, `MaxStartups 60:30:120`, `LoginGraceTime 30`; key only; listens on the tailnet address; prints the public host key fingerprint | disable `ssh`, remove the drop-ins and the `ufw` rule | X10 | `--firewall`; trusted administrators |
| packet-rules | `ufw` active; rules present right after `# End required lines`; accept-routes on | only under WSL with `controller_lan`: `DROP` out and in on `eth0` in `/etc/ufw/before.rules`, `ufw reload`, restart `tailscaled`, `tailscale set --accept-routes`; with `controller_tailnet` `ping -M do -c 3 -s 1252` must pass | restore the backup, `ufw reload` | X11 | none |
| git-identity | global values | `user.name`, `user.email`, `init.defaultBranch main` | unset | X13 | controller's site sheet |
| shell-env | the PATH and `plangraph.env` lines stand above the early return of `.bashrc` (lines added by hand from the guide count) | add what is missing there, below the `umask` line, under WSL too | remove the block | X13 | none |
| config | required keys hold the expected values (other keys are kept); `genconfig check`; `env check --repo ~/code/plangraph` | `plangraph setup apply`; `host-roles`; `PG_URL` (replace the line, never add a second), `PG_TOKEN_FILE`, `PLANGRAPH_HOST_NAME`; `hosts.json`; `site.toml`; `host-sync.json`; `host-sync.env`; `genconfig write`. `remote_placement` is written false only for a new entry; an existing value is kept | restore backups | X13 | none |
| tokens | the two token files, gateway URL and key exist, regular, not empty, mode 0600; `plangraph keeper --as host-ID whoami` says role reader, and any other answer, a refused old token included, waits for the controller | nothing | none | X13 | controller places them |
| release | `host-sync --check-release CHECKOUT --current`; timer enabled and active | host profile (the file the readiness row names; a starter only when absent), `--install-host-profile`, both `--install-env`, build-target probe equals the work root, `--install-release`, `run --dry-run` | disable the units | X15 | none |
| wsl-guard | skip outside WSL, and when the host's entry in `~/.config/plangraph/fleet-launch-policy.json` has no `memory_source` `windows`; wait while the file or the entry is absent; done: both unit files equal `deploy/systemd/pg-wsl-cache-guard.{service,timer}`, the timer is enabled and active, and the service's `EnvironmentFile` `/etc/plangraph/wsl-cache-guard.env` exists (root-only: its presence is what `check` sees) | `plangraph host-sync --install-wsl-guard` with a root-owned copy of that file, read as the fleet user, then `systemctl enable --now pg-wsl-cache-guard.timer` (the install leaves it disabled) | disable the timer | X15 | controller's placement policy |
| spawnd | `pg-spawnd-serve.service` content, enabled and active | unit of `references/linux.md` L8, enable and start | disable and delete the unit | X15 | none |
| hooks | `core.hooksPath` is `tools/hooks`; `tools/hooks/commit-msg` and `~/.local/share/plangraph/hooks/pg-hook` executable | `commit-msg --install`, or `tools/hooks/install_hooks.sh --git` when the binary is absent (with `CARGO_TARGET_DIR` from `pg-spawnd host build-target`), then `--session-rust` | unset `core.hooksPath` | X15 | none |
| readiness | see "Readiness and its record" | publish the record | none | X15 | none |
| open | only with `--opened` | local `hosts.json` `remote_placement` true, `genconfig write` and `check` | set it back | X13 | controller opened the host first |

`agy` has no recorded installer and is reported `skip hand step`. The five sign-ins stand together in this order and are one block for the owner. Without a terminal they report `wait sign-in`. On a shared host without `--trusted-admins` the steps `tailscale`, the four logins, `data-repo`, `ssh` and `tokens` report `wait owner decision`.

### Readiness and its record

The probe is `pg-host-readiness --project CHECKOUT --profile FILE`, without `--json` (with it the exit code is 0 also when not ready). `FILE` is `configuration/hosts/HOST.toml` of the checkout when present, else `~/.config/plangraph/host-profile.toml`; the `release` step installs the same file. It passes when it exits 0 and prints `READY`. `--profile` is required: without it and without `--registry` the tool loads no profile and reports no drive drift. A missing file, or one whose `host` is not `--host`, is `missing`.

`plan` and `check` run only the probe. It writes no record, its own scratch folder is removed, and the detail says only whether the host passes now.

`apply` publishes. A record is accepted for 120 seconds (`rust/worker-core/src/host_readiness.rs::Record::refusal`), so `apply` counts the step done only when `Record::read` of `~/.local/state/plangraph` for HOST passes `refusal` at that moment and carries no `profile_drift`. An absent, stale or failed record makes it run the probe with `--registry ~/.config/plangraph/hosts.json --state ~/.local/state/plangraph`, which saves a new one. The tool saves it also when the probe fails on drive drift, so slice A makes `Record::refusal` refuse a record that carries `profile_drift`: every record with drift, old, new, local or copied, keeps the host closed. A copy of an earlier success that a placing host still holds stays accepted until placement itself measures its age above that limit, as with every readiness fact today. This item does not change that rule. The needs gate of `open` uses the probe alone.

### Saving and moving a checkout

Clean means that `git --no-optional-locks status --porcelain --untracked-files=all` prints no entry other than these, which are not saved, moved or removed: a folder (a nested repository or a linked worktree) and `tools/hooks/pre-commit`, which `commit-msg --install` writes and Git does not ignore. A checkout is moved when it is not clean, HEAD is not the default branch, or HEAD or the default branch differs from the fetched tip. The step waits for the owner, touching nothing, when the path is not a Git checkout, the index has unmerged entries, a merge, rebase, cherry-pick or bisect is open, or an ignored file or an entry set aside above sits at a path the tip tracks, so X12 shows that a tip which starts tracking `tools/hooks/pre-commit` leaves the custom hook in place. The collision check of the move covers every path in the work tree that the saved ref, or HEAD when nothing is saved, does not hold, ignored files included: the move is refused when, for such a path, the fetched tip has an entry at the path itself, at one of its parent folders that is not a tree, or below it, so a clean checkout with an unchanged tracked file at both tips still moves.

When there is something to lose, first save without touching the working tree. Copy the index to a private file and use it through `GIT_INDEX_FILE`; never start from an empty index, which drops local edits to tracked files that `.gitignore` matches. If `git write-tree` of the copy differs from HEAD's tree, commit that staged state with `git commit-tree`. Then bring the copy to the working tree (additions, changes and removals, but no untracked entry set aside above, also when another change triggers the save), `git write-tree`, and `git commit-tree` with a fixed installer identity and the parents HEAD, the local default branch and the staged commit if there is one. Create the ref with `git update-ref refs/heads/host-saved/<commit12> <commit> ''` (the empty old value refuses to overwrite) and verify it.

Only then run `git switch --discard-changes -C <default> <fetched tip>` (without that flag, `switch` keeps local edits or refuses) and `git clean -fd -e tools/hooks/pre-commit`, then check again. An interruption leaves either the untouched tree or a verified ref, and a repeat run saves what is left before moving on. The JSON report has one row per checkout, changed or not: `repo` (the `hosts.json` repository key), `default_ref`, `fetched_tip`, `before_head`, `head`, `local_changes`, `saved_ref`, `saved_head`, `saved_refs` (every `host-saved/` ref of the checkout).

### Downloads

`rust/plangraph-cli/src/runner/download.rs` keeps one implementation. `fetch_with` takes the expected hash and size when pinned, a byte limit, a total deadline, a redirect limit and a rule that accepts or refuses each URL; it follows redirects itself, up to that limit, and applies the rule to every one. `fetch` calls it with today's behaviour, ten redirects (the `ureq` default) included, so runner callers do not change. Host setup passes `https` only, five redirects, a byte limit and a deadline, pinned or not.

## Call paths

- E1. The installed `plangraph host-setup` command through `rust/plangraph-cli/src/main.rs::run`.
- E2. `plangraph_cli::host_setup::run` with a fake host: system steps.
- E3. The same entry: tools, network and sign-in steps, and the download function.
- E4. The same entry: repository, configuration, release and unit steps, and `card`.
- E5. `deploy/host-setup.sh --root DIR` run by a test whose fake commands are in `DIR/bin`.
- E6. `deploy/host-setup.ps1` dot-sourced by a test that defines a function for every external command and cmdlet.
- E7. `pg_worker_core::host_readiness::Record::refusal`, which placement asks about each saved record (`rust/worker-core/src/package_placement.rs:135`).

`host_setup::run(args, host, out)` takes a `Host` trait: captured command, interactive command, apply one `runner::steps::Step`, read one terminal line, file root, user id, bounded download. Slice A defines the whole trait; its production `download` refuses until slice B brings `fetch_with`, so B also changes `host_setup/host.rs`. Production uses fixed commands and root `/`; no flag or environment variable replaces it. Tests pass a fake host that records every call, answers by program name and fails any chosen one. Observations have a time limit through `rust/worker-core/src/host_command.rs::capture`.

The PowerShell file ends in `if ($MyInvocation.InvocationName -ne '.') { Invoke-Main }`. It reaches the system only through commands and cmdlets by name, `Read-Host` and two own functions (`Get-OwnerSid`, `Get-OsBuild`), so a test function shadows each.

## Reuse

- Step values and executor: `rust/plangraph-cli/src/runner/steps.rs::Step`, `execute` and the `runuser` form of `as_user` (slice A makes `steps` and `download` public in `runner/mod.rs`).
- Downloads: `rust/plangraph-cli/src/runner/download.rs::fetch`, extended as above.
- The target user's environment file: `rust/plangraph-cli/src/env.rs::load`.
- Files, locks and backups: `rust/plangraph-cli/src/atomic.rs`.
- `plangraph setup apply` and its `sccache` component: `rust/plangraph-cli/src/setup.rs::run_selected`. No second setup manifest.
- `plangraph host-sync` (`rust/plangraph-cli/src/host_sync.rs::run_cli`): `--install-host-profile`, `--install-env`, `--install-release`, `--check-release`, `--install-wsl-guard`. The installer writes no release unit itself.
- `plangraph genconfig` (`rust/worker-core/src/host_projection_cli.rs`), `plangraph env check` (`rust/plangraph-cli/src/env.rs`), `pg-host-readiness` (`deploy/manifest.toml`), `tools/hooks/install_hooks.sh`, `pg_worker_core::wsl::is_wsl`.
- Not used: `deploy/bootstrap.*` (component list and spawner catalog, a different job).

## Guide compared with the field notes (this branch)

The four guide commits of this branch are not on main yet. "Lacks" names what slice F writes down.

| Difference in the notes | Guide on this branch |
| --- | --- |
| features with `/norestart`, restart as its own step | partly: only the shared-machine rule skips the restart line; W1 still ends in it (`references/windows.md:27`) |
| exit code 3010; check other users and the way back in before a restart | lacks |
| priority `Idle`, all processors as the owner's choice | lacks: `BelowNormal` (`windows.md:74`) and the class rule for processors |
| distribution with `--location` on an SSD | carries |
| private ACL on that folder | lacks |
| user with `useradd` and `[user] default` | lacks: asks for a password (`windows.md:122`) |
| `conhost.exe --headless` | carries (`windows.md:240`) |
| S4U task at boot without a stored password, second trigger | lacks: stores the password (`windows.md:236`) |
| SSH and Tailscale inside Ubuntu | partly: only for shared machines (`windows.md:383`); W6 is still the default |
| L1b no longer limited to native Ubuntu | partly: allowed for WSL on a shared machine (`linux.md:36`) |
| `PermitRootLogin no`, `MaxStartups`, `LoginGraceTime`, `tailscale up --hostname` | lacks |
| packet rules on `eth0`, accept-routes, repeated checks | lacks |
| firewall rules that keep other accounts off the tailnet | lacks |
| measure the drive that holds the distribution | carries (`linux.md:223`) |
| work disk as a loop image inside the distribution | lacks: under WSL the guide uses a separate disk file (W3b) |
| `.bashrc` lines also under WSL | lacks: "Native Linux only" (`linux.md:322`) |
| `umask 022` first in both profiles | lacks |
| `wsl_distro` left out | carries (`register.md:132`) |
| scanner exclusions only with the owner's yes | carries (W8 and shared rule 5) |
| build `pg-host-readiness` | carries in R5 (`register.md:173`) |
| keep one `PG_URL` line; set local `remote_placement` after opening | lacks |
| enable the cache guard timer | lacks (`linux.md:391` says report it) |
| no `SCCACHE_DIR` by hand | lacks: R4 tells the reader to write it (`register.md:162`) |
| `commit-msg` may be missing; use `install_hooks.sh --git` | lacks (`linux.md:439`) |
| `claude auth login`, `codex login --device-auth` | partly (`linux.md:464`) |
| resume a left-over `.token.new` | lacks: the block overwrites it (`register.md:69`) |
| Windows SSH capability can fail with "source files not found" | carries (shared rule 7) |
| `muse` is reported missing by the release | lacks |

## Slices

Six slices, dispatched one after the other, each one writer session and one review of at most 25 files. A slice starts from main after the slice before it merged. The card and tree of this spec authorize slice A only. Before a later slice is dispatched, its row and write set below become the card and tree of that dispatch.

| Slice | Content | Tests it creates | Check | Window and estimate |
| --- | --- | --- | --- | --- |
| A | command, step contract, log, saved values, priority, packages, workdisk, trim, linger, decision index line, drift refusal of readiness records | X1 to X5, X26 | `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test cli --test host_setup` and `cargo test --locked --manifest-path rust/Cargo.toml -p pg-worker-core --test host_readiness` | 256k, 120000 |
| B | download rule, toolchains, agent-clis, tailscale, sign-ins, data-repo, ssh, packet-rules | X6 to X11 | `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_setup --test host_setup_user --test host_setup_network` | 256k, 135000 |
| C | repos, binaries, python, git-identity, shell-env, config, tokens | X12, X13, X25 | `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_setup_repos` | 256k, 120000 |
| D | release, wsl-guard, spawnd, hooks, readiness, open, `card` | X14, X15 | `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_setup_fleet` | 256k, 90000 |
| E | the two script files, their tests, CI input registry, allowlist line, line-ending rule | X16 to X24 | `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test host_setup_shell --test host_setup_windows` | 256k, 140000 |
| F | `skills/host-setup` points to the scripts and takes in every "lacks" row; `deploy/README.md` | none, reviewed by reading | `git diff --check` | 256k, 60000 |

The full check, run after slice E and again after slice F: `cargo test --locked --manifest-path rust/Cargo.toml -p plangraph-cli --test cli --test host_setup --test host_setup_user --test host_setup_network --test host_setup_repos --test host_setup_fleet --test host_setup_shell --test host_setup_windows`, then the `pg-worker-core` command of slice A.

Each path has one owning slice. The one exception: slices B, C and D each add their `mod` line and registry rows to `host_setup/mod.rs` of slice A, because a Rust module is declared in its parent. A docs-map fragment may name only existing pages, so slice A's three rules name `docs/host-setup.md` alone; a later slice adds its page to the rules that cover its files.

Write set of A (34): `rust/worker-core/src/host_readiness.rs`, `rust/worker-core/tests/host_readiness.rs`, `rust/plangraph-cli/src/{main.rs,lib.rs,runner/mod.rs,host_setup/mod.rs,host_setup/site.rs,host_setup/host.rs,host_setup/system.rs,host_setup/disk.rs}`, `rust/plangraph-cli/tests/{host_setup.rs,host_setup_support/mod.rs,host_setup_support/disk.rs,cli.rs}`, `rust/plangraph-cli/src/{fstab.rs,atomic.rs,runner/steps.rs,host_setup/image.rs,host_setup/mounts.rs}`, `rust/plangraph-cli/tests/host_setup_support/cases.rs`, `rust/worker-core/src/{cargo_build_target.rs,cargo_build_mount_probe.rs}` with `docs/ci-gate.md` and `deploy/systemd/README.md`, and the docs-map fragment of `fstab.rs`, `capabilities.toml`, `docs/host-setup.md`, `docs/keeper-operations.md` (mapped to `main.rs`), `docs-map.d/e9638934bc65106138a4b0566ffc4c60325dca14ca775f8f97ecd80a4bb381f6.map` (source rule), `docs-map.d/37f402d3c7c81340bac77cd62ff09735dad8780d3af58e40c793b85ff7e1ec0b.map` (test rule), `docs-map.d/db2e9c6982d98929add50fcd587b8d9fdd6df49c89cb1203f6a647a61937a4c2.map` (test support rule), `tools/new_code_decisions_index.txt`, `CONTRIBUTING.md` (mapped to the index), `changelog.d/AUTOOS-OUT-S6-INSTALLER.md`.

Files of B (10): `rust/plangraph-cli/src/{host_setup/tools.rs,host_setup/network.rs,host_setup/signin.rs,host_setup/host.rs,runner/download.rs}`, `rust/plangraph-cli/tests/{host_setup_user.rs,host_setup_network.rs}`, `docs/host-setup-user.md`, `changelog.d/AUTOOS-OUT-S6-INSTALLER-2.md`, and the lines in `host_setup/mod.rs`.

Files of C (6): `rust/plangraph-cli/src/host_setup/{repos.rs,config.rs}`, `rust/plangraph-cli/tests/host_setup_repos.rs`, `docs/host-setup-repos.md`, `changelog.d/AUTOOS-OUT-S6-INSTALLER-3.md`, and the lines in `host_setup/mod.rs`.

Files of D (6): `rust/plangraph-cli/src/host_setup/{release.rs,card.rs}`, `rust/plangraph-cli/tests/host_setup_fleet.rs`, `docs/host-setup-fleet.md`, `changelog.d/AUTOOS-OUT-S6-INSTALLER-4.md`, and the lines in `host_setup/mod.rs`.

Write set of E (12): `deploy/host-setup.ps1`, `deploy/host-setup.sh`, `rust/plangraph-cli/tests/{host_setup_shell.rs,host_setup_windows.rs}`, `rust/plangraph-cli/src/ci_select/rust-inputs.txt`, `docs/ci-gate.md`, `tools/new_code_allowlist.txt` (one line with D-7489 for the shell file), `docs/contributing/HOST-SETUP.md` (covers the `CONTRIBUTING.md` rule of the allowlist), `.gitattributes` (`deploy/host-setup.sh text eol=lf`), `docs/host-setup-scripts.md`, one docs-map fragment for `deploy/host-setup.*`, `changelog.d/AUTOOS-OUT-S6-INSTALLER-5.md`.

Write set of F (7): `skills/host-setup/SKILL.md`, `skills/host-setup/references/{windows.md,linux.md,register.md}`, `deploy/README.md`, `docs/host-classes.md` (mapped to the skill), `changelog.d/AUTOOS-OUT-S6-INSTALLER-6.md`.

## Tests

No test reaches a live host, a network or a package manager. Every X row fails at the base because the command and the two files do not exist; X26 fails there because `refusal` ignores drive drift.

- X1. E1, changed. cargo target cli::host_setup_validates_invocation. Asserts B1's observable result. File `rust/plangraph-cli/tests/cli.rs`.
- X2. E2, changed. cargo target host_setup::apply_is_check_first_and_repeatable. Asserts B2's observable result. Fake apt, dpkg-query and loginctl.
- X3. E2, changed. cargo target host_setup::failed_step_and_unmet_need_stop_only_what_depends. Asserts B2's observable result. A failed command, `--only` with a done and a missing need, log lines after each.
- X4. E2, changed. cargo target host_setup::priority_and_limits_come_first. Asserts B3's observable result. An interrupted run whose slice weights were written but not loaded is not done.
- X5. E2, changed. cargo target host_setup::disk_image_is_made_once_and_survives_interruption. Asserts B4's observable result. Fake blkid, mkfs, mount, findmnt and losetup; an interrupted image and a second run; the recorded UUID missing, different and on the mounted image; a mounted file system and a named folder used as they are; a folder of somebody else; another row and another image left alone; a hand-built host without `--work-root`.
- X6. E3, changed. cargo target host_setup_user::download_rule_bounds_every_hop. Asserts B5's observable result. A local listener below the real function: refused scheme, redirect to a refused URL, a sixth redirect for host setup while `fetch` still follows ten, oversize body, stalled body, temporary file removed.
- X7. E3, changed. cargo target host_setup_user::sign_ins_wait_for_the_owner. Asserts B6's observable result. Fake tailscale, gh, codex, claude, opencode; shared without trust; signed in but no credential helper.
- X8. E3, changed. cargo target host_setup_user::secrets_never_reach_arguments_or_log. Asserts B6's observable result.
- X9. E3, changed. cargo target host_setup_user::tools_are_installed_at_the_pins. Asserts B7's observable result. Fake rustup, npm; no consent, no vendor fetch.
- X10. E3, changed. cargo target host_setup_network::ssh_waits_for_firewall_consent_and_is_key_only. Asserts B8's observable result. Fake apt, sshd, ufw, systemctl. A written but not loaded listening address is not done.
- X11. E3, changed. cargo target host_setup_network::packet_rules_drop_on_eth0_once. Asserts B9's observable result. Fake ufw, ping, tailscale. Rules written but not loaded are not done.
- X12. E4, changed. cargo target host_setup_repos::local_changes_are_saved_before_the_branch_moves. Asserts B10's observable result. Real git in a temporary repository: dirty, untracked, a staged state that differs from the file, an edited tracked file that `.gitignore` matches, a clean checkout on another branch, a diverged default branch, a nested repository, a linked worktree and `tools/hooks/pre-commit` left alone and absent from the saved commit, an open merge, interruption after the ref and during the move. The collision check of the move covers every path in the work tree that the saved ref, or HEAD when nothing is saved, does not hold, ignored files included: the move is refused when, for such a path, the fetched tip has an entry at the path itself, at one of its parent folders that is not a tree, or below it, so a clean checkout with an unchanged tracked file at both tips still moves.
- X13. E4, changed. cargo target host_setup_repos::config_waits_for_controller_files_and_keeps_placement. Asserts B11's observable result.
- X14. E4, changed. cargo target host_setup_fleet::card_prints_closed_registry_entry. Asserts B12's observable result.
- X15. E4, changed. cargo target host_setup_fleet::release_units_guard_hooks_and_readiness. Asserts B13's observable result. Fake host-sync, systemctl, install_hooks and readiness, including its arguments under `check`; an `apply` over an absent, a stale, a failed and a fresh record; a fresh record with drive drift, which is not done; a drifted fallback profile, whose saved record `refusal` refuses; a policy without the host and one without Windows memory; a missing guard environment file. A `spawnd` unit written but not reloaded is not done.
- X16. E5, changed. cargo target host_setup_shell::creates_the_user_once_and_asks_for_a_restart. Asserts B14's observable result. Fake id, useradd; a `wsl.conf` already right while systemd is not running.
- X17. E5, changed. cargo target host_setup_shell::root_builds_its_own_copy_and_hands_over. Asserts B15's observable result. Fake apt-get, git, curl, rustup, cargo, nice, runuser; a start without root; a missing `built-head` and a half-made `src.new`.
- X18. E5, changed. cargo target host_setup_shell::two_scripts_stay_within_400_lines. Asserts B15's observable result.
- X19. E6, changed. cargo target host_setup_windows::check_and_plan_change_nothing. Asserts B16's observable result.
- X20. E6, changed. cargo target host_setup_windows::one_elevation_runs_the_checked_bytes. Asserts B16's observable result. Fake Start-Process; the test decodes and runs the command, once unchanged and once after altering each file; `-NoProfile`, the full path, and a pre-made folder of another owner.
- X21. E6, changed. cargo target host_setup_windows::admin_steps_compare_the_whole_state. Asserts B17's observable result. Tasks with a wrong principal, a missing trigger and a disabled state.
- X22. E6, changed. cargo target host_setup_windows::disk_format_is_bound_to_the_disk_identity. Asserts B17's observable result. A same-size replacement under the same number, a disk without a serial number, interruption after initialization and after partitioning.
- X23. E6, changed. cargo target host_setup_windows::restart_needs_yes_and_shared_is_never_restarted. Asserts B18's observable result.
- X24. E6, changed. cargo target host_setup_windows::resume_installs_the_distribution_and_runs_the_protected_shell. Asserts B18's observable result. An existing distribution with wrong rights and one on C: of a shared computer.
- X25. E4, changed. cargo target host_setup_repos::binaries_and_python_build_niced_once. Asserts B20's observable result. Fake cargo and uv.
- X26. E7, changed. cargo target host_readiness::a_record_with_drive_drift_is_refused. Asserts B21's observable result. An accepted record becomes refused when drift is added to it. File `rust/worker-core/tests/host_readiness.rs`.

The PowerShell tests run `pwsh`, else `powershell.exe`. The current Windows CI job does not run `plangraph-cli` tests, so these run on the Linux job; the real Windows 5.1 behaviour is proven by B19. The writer of slice E needs an interpreter for the failing-first run.

## Non-goals

Native Windows fleet work, minting tokens, changing the controller's registry, opening the host, niceness per run (item HOST-RESOURCE-LIMITS), automatic undo, isolating the fleet user from the Windows owner under WSL, and changes to `deploy/bootstrap.*` or `.github/`.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | An unknown verb, step or flag, a call without --host, apply without --yes and a root step without root exit 2 and write nothing. | X1 |
| B2 | E2 | A first apply changes each missing step once and verifies it; a second changes nothing but an expired readiness record; apply logs one line per evaluated step; plan and check change no file; a failed step stops the run with exit 2; an unmet need waits and is not applied. | X2 X3 |
| B3 | E2 | The umask line and slice weights are the first changes; the memory limit appears only on native Ubuntu. | X4 |
| B4 | E2 | Only this installer's own image is made and formatted, and an interrupted one is redone; no device is formatted or named; the image is used only with its recorded UUID; a mounted file system or named folder is used as it is, and only missing folders are made; anything else is left alone. | X5 |
| B5 | E3 | A refused URL, first or redirected, is not followed; redirects (five for host setup, ten for the runner), size and time are bounded; temporary files are removed. | X6 |
| B6 | E3 | Signed-in services are skipped and the credential helper is repaired; without a terminal, or on a shared host without trust, the steps wait; no token or key value appears in an argument or the log. | X7 X8 |
| B7 | E3 | Pinned versions are installed, an existing Codex config is untouched, and no vendor installer is fetched without consent. | X9 |
| B8 | E3 | Without the firewall consent the ssh step waits; with it the firewall and key-only settings exist before sshd first starts and it listens on the tailnet address only. | X10 |
| B9 | E3 | Under WSL with a controller LAN both drop rules stand at the named place once and accept-routes is on; elsewhere nothing changes. | X11 |
| B10 | E4 | Dirty, staged, untracked and local-commit content is on a verified saved ref before the default branch moves to the fetched tip, also when diverged, on another branch and after an interruption; the tree then matches the tip and the report names the ref; the ref holds no untracked entry that was set aside. | X12 |
| B11 | E4 | The config files are written with one PG_URL line and no mount or cache variable; a new host is closed and an open one stays open; token steps wait and never read a token. | X13 |
| B20 | E4 | Missing binaries and the Python environment are built niced once. | X25 |
| B21 | E7 | An accepted readiness record is refused once it carries drive drift; a record without drift is judged as before. | X26 |
| B12 | E4 | card prints the host card and a registry entry with remote_placement false and no secret. | X14 |
| B13 | E4 | Release, units, guard, spawnd, hooks and readiness run in order; check publishes no readiness record, apply publishes one when none is fresh; a readiness miss fails the run and leaves no record that placement accepts on this host; a copy on another host ends when placement measures its age above the limit of `Record::refusal`. | X15 |
| B14 | E5 | The user is created once without a password, wsl.conf names that user, the run exits 10 and the next run skips. | X16 |
| B15 | E5 | A start without root changes nothing; root builds niced from its own checkout, runs only its own binaries and hands all flags on; both script files together have at most 400 lines. | X17 X18 |
| B16 | E6 | Check and plan change nothing without elevation; at most one profile-free elevation; a changed file or a foreign folder is refused; values are validated; no secret is an argument. | X19 X20 |
| B17 | E6 | Admin steps compare the whole state, never restart, set Idle priority and an S4U boot task; a drive with a file system is never formatted; a raw disk is formatted only when its identity matches the consent, and partial work is finished. | X21 X22 |
| B18 | E6 | A restart needs a typed yes and never happens on a shared computer; resume never elevates, keeps a .wslconfig backup, checks the distribution's folder and rights and runs only the protected files. | X23 X24 |
| B19 | E6 | A real Windows computer and a real Ubuntu computer reach readiness with one admin prompt, survive a restart and stay usable while a run works. | judged: needs real hardware and the owner's GO / both logs end in readiness ok, priority reads Idle on Windows and the work disk is mounted after the restart / the two host logs and the receipt of one research run |
