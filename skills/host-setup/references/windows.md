# Windows part (Windows 11 with WSL2)

## Contents

W1 WSL features, W2 `.wslconfig`, W2b WSL priority, W3 Ubuntu, W3b work drive, W4 tailscale,
W5 systemd and keep-alive, W6 OpenSSH server, W7 power, W8 scanner exclusions, Shared machine.

Not tested on a fresh machine. "Admin" blocks run in an elevated PowerShell (operator: block 1
and, after the restart, the rest). Every block can be repeated. The Claude Code session on
Windows may run the non-elevated checks itself. A shell does not see a program that `winget`
installed after it started, so the blocks call such programs by full path. Placeholders:
`<host-id>`, `<fleet-user>` (Linux user inside WSL), `<windows-user>` (SSH account),
`<controller-public-key>` (W6).

The admin PowerShell must run as the same account as the owner's normal one: `whoami` prints the
same in both. If Windows asks for another account's password, stop and report: W5, W6 and W8
would then act on the wrong account.

## W1 WSL features (admin, then restart)

Check: `wsl --status` succeeds and `wsl -l -v` lists a version 2 distribution. Then skip to W2.

```powershell
dism.exe /online /enable-feature /featurename:Microsoft-Windows-Subsystem-Linux /all /norestart
dism.exe /online /enable-feature /featurename:VirtualMachinePlatform /all /norestart
wsl --install --no-distribution
Restart-Computer
```

Fails: error `0x80370102` means virtualization is off in the firmware (operator).

## W2 `.wslconfig` (limits from the first minute)

Check: `Get-Content $env:USERPROFILE\.wslconfig`. Keep an existing file unless its limits are wrong.
Set `$class` to the class of the host (`restricted` or `worker`, register.md R1). Class `restricted`
gets at most half of the logical processors and half of the memory. Class `worker` gets all but two
processors, and all but 8 GB of memory (all but 16 GB from 64 GB up). `memory` and `processors` are
keys of `[wsl2]`; `memory` takes a size such as `12GB`.

```powershell
$class = 'worker'   # or 'restricted'
$div = 2            # 3 on a shared machine (Shared machine, below)
$swapLine = ''      # shared machine: swapFile=<drive>:\\wsl\\swap.vhdx
$cfg = "$env:USERPROFILE\.wslconfig"
$ram = [math]::Floor((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
$cpu = [Environment]::ProcessorCount
if ($class -eq 'restricted') { $mem = [math]::Floor($ram / $div); $proc = [math]::Max(1, [math]::Floor($cpu / $div)) }
else { $reserve = if ($ram -ge 64) { 16 } else { 8 }; $mem = $ram - $reserve; $proc = [math]::Max(2, $cpu - 2) }
if (Test-Path $cfg) { Copy-Item $cfg "$cfg.bak-$(Get-Date -Format yyyyMMddHHmm)" }
@"
[wsl2]
memory=${mem}GB
processors=$proc
swap=8GB
$swapLine

[experimental]
autoMemoryReclaim=gradual
sparseVhd=true
"@ | Set-Content -Encoding ascii $cfg
wsl --shutdown
```

Read back, after WSL has started again (`wsl -d Ubuntu-24.04 --exec true`):
`Get-Content $env:USERPROFILE\.wslconfig` shows `memory=<mem>GB` and `processors=<proc>`;
`wsl -d Ubuntu-24.04 --exec nproc` prints `<proc>`; `wsl -d Ubuntu-24.04 --exec free -g` shows a
`Mem:` total of `<mem>` or one less (kernel overhead).

A machine with under 16 GB RAM is not worth registering as a writer host.

## W2b WSL runs at low priority (admin)

The WSL virtual machine is the Windows process `vmmemWSL`. A scheduled task sets its priority class
to `BelowNormal` at logon and every 5 minutes (the process is new after each WSL start). The task
runs as SYSTEM and starts hidden.

```powershell
$cmd = 'Get-Process -Name vmmemWSL -ErrorAction SilentlyContinue | ForEach-Object { $_.PriorityClass = "BelowNormal" }'
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
$a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -WindowStyle Hidden -EncodedCommand $enc"
$t = @((New-ScheduledTaskTrigger -AtLogOn),
  (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 5) -RepetitionDuration (New-TimeSpan -Days 9999)))
$p = New-ScheduledTaskPrincipal -UserId "SYSTEM" -LogonType ServiceAccount -RunLevel Highest
Register-ScheduledTask -TaskName "plangraph-wsl-priority" -Action $a -Trigger $t -Principal $p -Force
Start-ScheduledTask -TaskName "plangraph-wsl-priority"
Start-Sleep 5
(Get-Process -Name vmmemWSL).PriorityClass
```

Read back: the last line prints `BelowNormal` (the process exists while a distribution runs; start
one first with `wsl -d Ubuntu-24.04 --exec true`, and keep-alive W5 holds it). The task shows
`(Get-ScheduledTask -TaskName plangraph-wsl-priority).Triggers.Count` = `2`.

## W3 Ubuntu

```powershell
$have = (wsl -l -q) -replace "`0","" | ForEach-Object { $_.Trim() }
if ($have -notcontains "Ubuntu-24.04") { wsl --install -d Ubuntu-24.04 }
wsl -l -v
wsl --set-default Ubuntu-24.04
```

The first start asks for the Linux user name and password: use `<fleet-user>` (operator).
Proof: `wsl -l -v` lists exactly `Ubuntu-24.04` with version 2.

## W3b work drive (disk image on the drive with the most free space)

Builds and worktrees need their own ext4 file system (linux.md L4). On Windows it is a disk image
on the fixed drive with the most free space, mounted into WSL under the name `pgwork`, so the work
root is `/mnt/wsl/pgwork`. Rules: this step creates one new file and formats only that new image;
it never formats a drive or partition and never touches an existing image. A drive that holds a
file system is formatted only after the owner types a yes in the session.

List the drives (admin not needed). Read back: one row per fixed drive, most free first.

```powershell
Get-Volume | Where-Object { $_.DriveType -eq 'Fixed' -and $_.DriveLetter } | Sort-Object SizeRemaining -Descending |
  Format-Table DriveLetter, FileSystemType, @{n='FreeGB';e={[math]::Floor($_.SizeRemaining/1GB)}}, @{n='SizeGB';e={[math]::Floor($_.Size/1GB)}} -AutoSize
```

Create, format and mount (admin; Ubuntu from W3 exists). The image is sparse (`expandable`) and
takes 80 percent of the free space; it stops below 40 GB.

```powershell
& {
$v = Get-Volume | Where-Object { $_.DriveType -eq 'Fixed' -and $_.DriveLetter } | Sort-Object SizeRemaining -Descending | Select-Object -First 1
$gb = [math]::Floor($v.SizeRemaining / 1GB * 0.8)
$max = 0   # shared machine: 400 (Shared machine, below)
if ($max -gt 0) { $gb = [math]::Min($gb, $max) }
if ($gb -lt 40) { throw "only $gb GB usable on $($v.DriveLetter):, 40 needed" }
$img = "$($v.DriveLetter):\wsl\pgwork.vhdx"
if (Test-Path $img) { "image exists, not touched: $img"; return }
New-Item -ItemType Directory -Force (Split-Path $img) | Out-Null
$dp = Join-Path $env:TEMP "pgwork.dsp"
"create vdisk file=`"$img`" maximum=$($gb * 1024) type=expandable" | Set-Content -Encoding ascii $dp
diskpart /s $dp
Remove-Item $dp
$before = @(wsl -d Ubuntu-24.04 --exec lsblk -dn -o NAME)
wsl --mount --vhd $img --bare
$dev = @(wsl -d Ubuntu-24.04 --exec lsblk -dn -o NAME) | Where-Object { $before -notcontains $_ }
if (@($dev).Count -ne 1) { throw "cannot tell the new disk: $dev" }
wsl -d Ubuntu-24.04 -u root --exec sh -c "[ -z `"`$(blkid -p /dev/$dev)`" ] && mkfs.ext4 -q /dev/$dev"
wsl --unmount $img
$a = New-ScheduledTaskAction -Execute "wsl.exe" -Argument "--mount --vhd $img --name pgwork"
$t = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
$p = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -RunLevel Highest
Register-ScheduledTask -TaskName "plangraph-work-disk" -Action $a -Trigger $t -Principal $p -Force
Start-ScheduledTask -TaskName "plangraph-work-disk"
}
```

Read back: `wsl -d Ubuntu-24.04 --exec findmnt -n -o FSTYPE,TARGET /mnt/wsl/pgwork` prints
`ext4 /mnt/wsl/pgwork`; `(Get-ScheduledTask -TaskName plangraph-work-disk).State` prints `Ready`.
Set `WORK_ROOT=/mnt/wsl/pgwork`; the L4 image block is then skipped (the mount exists).
`wsl --shutdown` detaches the disk: run `Start-ScheduledTask -TaskName plangraph-work-disk` again.
The host profile gets the keys the profile schema has, no others (`plangraph host-profile check <file>` rejects
an unknown key):

```toml
[[drives]]
path = "/mnt/wsl/pgwork"
roles = ["build", "worktree"]
order = 1
min_free_gb = 20
[drives.wsl]
vhdx = '<drive>:\wsl\pgwork.vhdx'
task = "plangraph-work-disk"
```

## W4 tailscale (on Windows, operator signs in)

```powershell
& {
$ts = "$env:ProgramFiles\Tailscale\tailscale.exe"
if (-not (Test-Path $ts)) {
  winget install --id Tailscale.Tailscale --exact --source winget --accept-source-agreements --accept-package-agreements
  if ($LASTEXITCODE -ne 0) { throw "winget failed with exit code $LASTEXITCODE" }
}
if (-not (Test-Path $ts)) { throw "tailscale is not installed: read the winget output" }
& $ts up
& $ts ip -4
& $ts status
}
```

Proof: the status output shows the controller. Record this host's address for register.md.

## W5 systemd in WSL and keeping WSL running

The command leaves one `systemd=true` under `[boot]` whether the section or the line exists or
not. Keep the script on one line and free of double quotes.

```powershell
$fix = @'
f=/etc/wsl.conf; touch $f; sed -i '/^[[:space:]]*systemd[[:space:]]*=/d' $f; grep -q '^\[boot\]' $f || printf '\n[boot]\n' >> $f; sed -i '/^\[boot\]/a systemd=true' $f
'@
wsl -d Ubuntu-24.04 -u root --exec sh -c $fix
wsl -d Ubuntu-24.04 --exec cat /etc/wsl.conf
wsl --shutdown
wsl -d Ubuntu-24.04 -- systemctl is-system-running
```

`running` or `degraded` passes.

The keep-alive task is its own step, also when systemd already runs. Check:
`(Get-ScheduledTask -TaskName plangraph-wsl-keepalive).State` prints `Running`.

WSL stops when its last process ends. This task keeps one process alive after logon (admin):

```powershell
$a = New-ScheduledTaskAction -Execute "wsl.exe" -Argument "-d Ubuntu-24.04 --exec sleep infinity"
$t = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
$s = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
Register-ScheduledTask -TaskName "plangraph-wsl-keepalive" -Action $a -Trigger $t -Settings $s -Force
Start-ScheduledTask -TaskName "plangraph-wsl-keepalive"
```

The task opens a console window while it runs. NOT AUTOMATED YET: a hidden launcher.
After a reboot the host is back only after the owner logs on.

## W6 OpenSSH server with key login only (admin, operator's OK: firewall change)

The fleet reaches a WSL host through Windows SSH and `wsl.exe` (`ssh_target` plus `wsl_distro`
in the registry). The SSH account `<windows-user>` is the Windows user that owns the distribution.
W4 must be done first: the firewall rule names the Tailscale interface.

`<controller-public-key>` is one line that the attended session on the controller supplies from
its `*.pub` file. It is a public key, not a secret; the private key never leaves the controller.

Paste the block as a whole. Any error stops it before `sshd` starts. The order matters: the
firewall rule is limited to the tailnet and login is key-only before the first start.

```powershell
& {
$ErrorActionPreference = "Stop"
$key = "<controller-public-key>"
if ($key -notmatch '^(ssh-|ecdsa-)') { throw "put the controller's public key line into `$key" }
$user = $env:USERNAME.ToLower()
if (-not (Get-NetAdapter -Name "Tailscale" -ErrorAction SilentlyContinue)) { throw "no network adapter named Tailscale: do W4 first" }
Get-WindowsCapability -Online -Name OpenSSH.Server* | Add-WindowsCapability -Online | Out-Null

$rule = "OpenSSH-Server-In-TCP"
if (Get-NetFirewallRule -Name $rule -ErrorAction SilentlyContinue) {
  Set-NetFirewallRule -Name $rule -InterfaceAlias "Tailscale" -Profile Any
} else {
  New-NetFirewallRule -Name $rule -DisplayName "OpenSSH Server" -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -InterfaceAlias "Tailscale" -Profile Any | Out-Null
}

$bin = "$env:SystemRoot\System32\OpenSSH"
$dir = "$env:ProgramData\ssh"
if (-not (Test-Path $dir)) {
  New-Item -ItemType Directory $dir | Out-Null
  icacls $dir /inheritance:r /grant "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-11:(OI)(CI)RX" | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "icacls failed on $dir : sshd was not started" }
}
$conf = "$dir\sshd_config"
if (-not (Test-Path $conf)) { Copy-Item "$bin\sshd_config_default" $conf }
Copy-Item $conf "$conf.bak-$(Get-Date -Format yyyyMMddHHmmss)"
$old = (Get-Content -Raw $conf) -replace "(?s)# BEGIN plangraph.*?# END plangraph\r?\n", ""
$new = "# BEGIN plangraph`r`nPubkeyAuthentication yes`r`nPasswordAuthentication no`r`nAuthenticationMethods publickey`r`nAllowUsers `"$user`"`r`n# END plangraph`r`n"
Set-Content -Encoding ascii -NoNewline $conf ($new + $old)

$file = "$dir\administrators_authorized_keys"
if (-not (Test-Path $file) -or -not (Select-String -SimpleMatch -Quiet $key $file)) { Add-Content -Encoding ascii $file $key }
icacls $file /inheritance:r /grant "*S-1-5-32-544:F" /grant "*S-1-5-18:F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "icacls failed on the key file: sshd was not started" }

& "$bin\ssh-keygen.exe" -A
if ($LASTEXITCODE -ne 0) { throw "ssh-keygen failed: sshd was not started" }
& "$bin\sshd.exe" -t
if ($LASTEXITCODE -ne 0) { throw "sshd_config is invalid: sshd was not started" }
Set-Service sshd -StartupType Automatic
Restart-Service sshd
& "$bin\ssh-keygen.exe" -lf "$dir\ssh_host_ed25519_key.pub"
}
```

The last line prints this host's key fingerprint. Every account and machine that connects
records the host key itself, under the exact address it will use and after comparing the
fingerprint, because every later connection runs with `BatchMode=yes`: the controller session,
and also the router's account where it sends tokens (register.md R2) from another account or
machine. For that account, run the block above again with its public key as `$key`.

```sh
f=$(mktemp); ssh-keyscan -t ed25519 '<address>' > "$f"; ssh-keygen -lf "$f"   # compare with the host's line
cat "$f" >> ~/.ssh/known_hosts; rm -f "$f"                                  # only when they match
```

Proof, from the controller:
`ssh -o BatchMode=yes <windows-user>@<address> "wsl -d Ubuntu-24.04 --exec id -un"` prints
`<fleet-user>`. Fails: `Permission denied` means the account is not an administrator or
`AllowUsers` names another one. A native Linux host: linux.md "Native Ubuntu: network and SSH".

## W7 power (admin)

While plugged in the machine must not sleep; on battery keep the owner's settings.

```powershell
powercfg /change standby-timeout-ac 0
powercfg /change hibernate-timeout-ac 0
powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 0
powercfg /setactive SCHEME_CURRENT
```

## W8 scanner exclusions for build folders (admin, operator's OK)

Builds run inside the WSL disk. Exclude the distribution's virtual disk folder and the WSL
processes, not the user's profile.

```powershell
$base = (Get-ChildItem HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss |
  ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object DistributionName -like 'Ubuntu*' | Select-Object -First 1).BasePath
$base = $base -replace '^\\\\\?\\', ''
Add-MpPreference -ExclusionPath $base
Add-MpPreference -ExclusionProcess "vmmemWSL","wslhost.exe"
(Get-MpPreference).ExclusionPath
```

## Shared machine (several administrators or other users, class `restricted`)

Applies when other people use the computer or hold administrator rights. Every rule below adds
to the steps above; where it differs, it wins.

1. **No restart by the agent.** Never run `Restart-Computer` or `shutdown`; skip that line of W1.
   Where a step needs a restart, print `RESTART NEEDED: <step>` and stop. The owner restarts. After
   it, W1 passes its check (`wsl --status` succeeds).
2. **Limits are a third.** In W2 set `$class = 'restricted'` and `$div = 3`: processors and memory
   are the logical processors and the memory in GB divided by 3, rounded down, at least 1
   processor. Example: 36 logical processors and 128 GB give `processors=12` and `memory=42GB`.
   Read back as in W2: `nproc` prints `12`.
3. **Work image at most 400 GB.** In W3b set `$max = 400`, also when more is free. Read back:
   `(Get-Item "<drive>:\wsl\pgwork.vhdx").Length / 1GB` prints a size well under 400 (the file
   is sparse), and `wsl -d Ubuntu-24.04 --exec df -BG /mnt/wsl/pgwork` shows at most `400G`.
4. **The distribution is not on C:.** Pick the fixed drive other than C: with the most free space.
   Install there (`--location` is an option of `wsl --install`; `wsl --manage` needs WSL 2.5 or
   newer, check `wsl --version`):

```powershell
$d = (Get-Volume | Where-Object { $_.DriveType -eq 'Fixed' -and $_.DriveLetter -and $_.DriveLetter -ne 'C' } |
  Sort-Object SizeRemaining -Descending | Select-Object -First 1).DriveLetter
$dir = "${d}:\wsl\Ubuntu-24.04"
New-Item -ItemType Directory -Force $dir | Out-Null
wsl --install -d Ubuntu-24.04 --location $dir        # new distribution (replaces the W3 install line)
# wsl --manage Ubuntu-24.04 --move $dir              # distribution already installed on C:
```

   Read back: `(Get-ChildItem HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss | Where-Object { $_.GetValue("DistributionName") -eq "Ubuntu-24.04" }).GetValue("BasePath")`
   prints a path that starts with `\\?\<d>:\wsl`, not `C:`. Then set the swap file to the same
   drive: in the W2 block set `$swapLine = "swapFile=${d}:\\wsl\\swap.vhdx"` (backslashes escaped
   as the `.wslconfig` format requires) and run W2 again. Read back: `Select-String swapFile $env:USERPROFILE\.wslconfig`
   prints `swapFile=<d>:\\wsl\\swap.vhdx`.
5. **W7 and W8 only after the owner's yes.** Ask once, in the block with the other admin steps;
   without a yes skip both and report them as skipped. W6 (SSH, firewall) keeps its own OK.
6. **No logins, tokens or keys before the owner decides about the other administrators.** An
   administrator of Windows can read every file in the distribution, including login state, token
   files and keys. Ask the owner first whether the other administrators are trusted. Until he
   answers, do not do the tailscale sign-in (W4), the SSH key (W6), the logins of linux.md L4 and
   L10, or the tokens of register.md R2; report them as waiting. If he declines, stop and
   report the host as not registered.
