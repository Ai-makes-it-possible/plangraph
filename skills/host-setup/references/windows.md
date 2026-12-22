# Windows part (Windows 11 with WSL2)

## Contents

W1 WSL features, W2 `.wslconfig`, W2b WSL priority, W3 Ubuntu, W3b work drive, W4 tailscale, W5 systemd and keep-alive,
W6 OpenSSH server, W6b two Tailscale clients, W7 power, W8 scanner exclusions, Shared machine.

Not tested as a whole on a fresh machine. "Admin" blocks run in an elevated PowerShell (operator: block 1 and, after
the restart, the rest). Every block can be repeated. The Claude Code session on Windows may run the non-elevated checks
itself. A shell does not see a program that `winget` installed after it started, so the blocks call such programs
by full path. Placeholders: `<host-id>`, `<fleet-user>` (Linux user inside WSL), `<windows-user>` (SSH account),
`<controller-public-key>` (W6).

The admin PowerShell must run as the same account as the owner's normal one: `whoami` prints the same in both. If Windows
asks for another account's password, stop and report: W5, W6 and W8 would then act on the wrong account.

## W1 WSL features (admin, then restart)

Check: `wsl --status` succeeds and `wsl -l -v` lists a version 2 distribution. Then skip to W2.

```powershell
& {
foreach ($f in 'Microsoft-Windows-Subsystem-Linux', 'VirtualMachinePlatform') {
  dism.exe /online /enable-feature "/featurename:$f" /all /norestart
  if ($LASTEXITCODE -notin 0, 3010) { throw "dism failed for $f ($LASTEXITCODE)" }
}
wsl --install --no-distribution
}
```

Exit code 3010 from `dism` means "restart needed". The restart is its own step. Before it: `quser` lists no other signed-in user, or they agreed (no clear answer: ask the owner); and the way back in does
not depend on Tailscale on Windows, which connects only after sign-in unless unattended mode is on. Then `Restart-Computer`.

Fails: error `0x80370102` means virtualization is off in the firmware (operator).

## W2 `.wslconfig` (limits from the first minute)

Check (skip when all pass): `Get-Content $env:USERPROFILE\.wslconfig` has the `memory` and `processors` values below,
and the read-back commands show them live. Right file but old live values: run `wsl --shutdown` only. The block
replaces the whole file (carry other settings over from the backup) and its `wsl --shutdown` stops running work: run
either only when no work runs. Set `$class` to the class of the host (`restricted` or `worker`, register.md R1). Class
`restricted` gets half of the memory, class `worker` all but 8 GB (all but 16 GB from 64 GB up); set `$mem` to another
figure when the owner names one. Every class gets all logical processors: WSL runs at priority `Idle` (W2b), so Windows
work goes first. `memory` and `processors` are keys of `[wsl2]`; `memory` takes a size such as `12GB`.

```powershell
& {
$ErrorActionPreference = "Stop"   # a failed backup or write ends here, before the shutdown
$class = 'worker'   # or 'restricted'
$div = 2            # 3 on a shared machine (Shared machine, below)
$swapLine = ''      # shared machine: swapFile=<drive>:\\wsl\\swap.vhdx
$cfg = "$env:USERPROFILE\.wslconfig"
$ram = [math]::Floor((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
$cpu = [Environment]::ProcessorCount
if ($class -eq 'restricted') { $mem = [math]::Floor($ram / $div) }
else { $reserve = if ($ram -ge 64) { 16 } else { 8 }; $mem = $ram - $reserve }
if (Test-Path $cfg) { Copy-Item $cfg "$cfg.bak-$(Get-Date -Format yyyyMMddHHmm)" }
@"
[wsl2]
memory=${mem}GB
processors=$cpu
swap=8GB
$swapLine

[experimental]
autoMemoryReclaim=gradual
sparseVhd=true
"@ | Set-Content -Encoding ascii $cfg
wsl --shutdown
}
```

Read back, after WSL has started again (`wsl -d Ubuntu-24.04 --exec true`): `.wslconfig` shows `memory=<mem>GB` and
`processors=<cpu>`; `wsl -d Ubuntu-24.04 --exec nproc` prints `<cpu>`; `wsl -d Ubuntu-24.04 --exec free -g` shows a
`Mem:` total of `<mem>` or one less (kernel overhead).

A machine with under 16 GB RAM is not worth registering as a writer host.

## W2b WSL runs at priority Idle (admin)

The WSL virtual machine is the Windows process `vmmemWSL`; WSL has no priority setting of its own. A scheduled task sets
the priority class to `Idle` at logon and every 5 minutes (the process is new after each WSL start). The task runs hidden
as SYSTEM: without admin rights Windows answers "Access is denied".

```powershell
$cmd = 'Get-Process -Name vmmemWSL -ErrorAction SilentlyContinue | ForEach-Object { $_.PriorityClass = "Idle" }'
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
$a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -WindowStyle Hidden -EncodedCommand $enc"
$t = @((New-ScheduledTaskTrigger -AtLogOn),
  (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 5) -RepetitionDuration (New-TimeSpan -Days 9999)))
$p = New-ScheduledTaskPrincipal -UserId "SYSTEM" -LogonType ServiceAccount -RunLevel Highest
$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Minutes 2)
Register-ScheduledTask -TaskName "plangraph-wsl-priority" -Action $a -Trigger $t -Principal $p -Settings $s -Force
Start-ScheduledTask -TaskName "plangraph-wsl-priority"
Start-Sleep 5
(Get-Process -Name vmmemWSL).PriorityClass
```

Read back: the last line prints `Idle` (the process exists while a distribution runs; start
one first with `wsl -d Ubuntu-24.04 --exec true`, and keep-alive W5 holds it). The task shows
`(Get-ScheduledTask -TaskName plangraph-wsl-priority).Triggers.Count` = `2`.

## W3 Ubuntu

The distribution goes on the drive that `Get-WorkDrive` picks: an SSD with at least 100 GB free, the one with the most
free space; a hard disk only when no SSD has that much. A drive the owner names wins. The folder `<d>:\wsl` is created
for the owner, SYSTEM and Administrators only; if it exists already, check `icacls <d>:\wsl` and stop when it is another
user's. `Get-WorkDrive` maps each volume to its physical disk (`Get-PhysicalDisk`, `MediaType` is `SSD` or `HDD`). W3b
uses both functions; define them again in a new session.

```powershell
function Get-WorkDrive([switch]$NotC, [switch]$All) {
  $v = Get-Volume | Where-Object { $_.DriveType -eq 'Fixed' -and $_.DriveLetter -and (-not $NotC -or $_.DriveLetter -ne 'C') } | ForEach-Object {
    $pd = Get-Partition -DriveLetter $_.DriveLetter | Get-Disk | Get-PhysicalDisk | Select-Object -First 1
    [pscustomobject]@{ Letter = $_.DriveLetter; Media = [string]$pd.MediaType; FreeGB = [math]::Floor($_.SizeRemaining / 1GB) }
  }
  if ($All) { return $v | Sort-Object FreeGB -Descending }
  $ssd = $v | Where-Object { $_.Media -eq 'SSD' -and $_.FreeGB -ge 100 } | Sort-Object FreeGB -Descending | Select-Object -First 1
  if ($ssd) { $ssd } else { $v | Sort-Object FreeGB -Descending | Select-Object -First 1 }
}
function New-WslRoot($d) {   # <d>:\wsl, made only when missing
  $root = "${d}:\wsl"
  if (-not (Test-Path $root)) {
    New-Item -ItemType Directory $root | Out-Null
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    icacls $root /inheritance:r /grant "*${sid}:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" | Out-Null
    if ($LASTEXITCODE -ne 0) { Remove-Item $root; throw "icacls failed on $root" }
  }
  $root
}
& {
$have = (wsl -l -q) -replace "`0","" | ForEach-Object { $_.Trim() }
if ($have -contains "Ubuntu-24.04") { wsl -l -v; wsl --set-default Ubuntu-24.04; return }   # there: install nothing
$d = (Get-WorkDrive).Letter    # shared machine: (Get-WorkDrive -NotC).Letter
if (-not $d) { throw "no drive found, nothing created" }
$root = New-WslRoot $d
$dir = "$root\Ubuntu-24.04"
New-Item -ItemType Directory -Force $dir | Out-Null
wsl --install -d Ubuntu-24.04 --location $dir --no-launch
if ($LASTEXITCODE -ne 0) { throw "wsl --install failed" }
wsl -l -v
wsl --set-default Ubuntu-24.04
}
```

`--no-launch` installs without the first start; start it once with `wsl -d Ubuntu-24.04`: it asks for the Linux user
name and password, use `<fleet-user>` (operator); other calls into the distribution wait until that is answered. Read
back: `Get-WorkDrive -All` lists every fixed drive with `Media` and `FreeGB`; `wsl -l -v` lists exactly `Ubuntu-24.04`
with version 2; the registry value `BasePath` of the distribution (`(Get-ChildItem
HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss | Where-Object { $_.GetValue("DistributionName") -eq
"Ubuntu-24.04" }).GetValue("BasePath")`) starts with `\\?\<d>:\wsl`.

## W3b work drive (disk image on an SSD, else the drive with the most free space)

Builds and worktrees need their own ext4 file system (linux.md L4). On Windows it is a disk image on the drive that
`Get-WorkDrive` picks (W3), mounted into WSL under the name `pgwork`, so the work root is `/mnt/wsl/pgwork`. Never format a
drive or partition; a drive that holds a file system is formatted only after the owner types a yes in the session.

Inside Ubuntu, `df` of a disk file shows only the file's size limit; the free space that counts is that of the Windows
drive that holds it (register.md R1). Freed space returns to Windows only from a sparse disk file mounted with `discard`: WSL mounts the distribution so and W2 asks for a sparse one (`sparseVhd`), and the L4
image in it has `discard`. A W3b image is `expandable`, not sparse: not tested whether it shrinks. Where WSL refuses a
sparse disk (it asks for `--allow-unsafe`), do not force it; report that the space stays with the file.

Create the image (admin; Ubuntu from W3 exists). It is sparse (`expandable`) and takes 80 percent
of the free space. The block stops below 40 GB and makes nothing when an image exists. The L4 image
inside Ubuntu (linux.md) needs no hand step. Not tested.

```powershell
& {
$old = @(Get-WorkDrive -All | ForEach-Object { "$($_.Letter):\wsl\pgwork.vhdx" } | Where-Object { Test-Path $_ })
if ($old) { "image exists, not touched: $old"; return }
$v = Get-WorkDrive
$gb = [math]::Floor($v.FreeGB * 0.8)
$max = 0   # shared machine: 400 (Shared machine, below)
if ($max -gt 0) { $gb = [math]::Min($gb, $max) }
if ($gb -lt 40) { throw "only $gb GB usable on $($v.Letter):, 40 needed" }
$root = New-WslRoot $v.Letter
$img = "$root\pgwork.vhdx"
$dp = [IO.Path]::GetTempFileName()
"create vdisk file=`"$img`" maximum=$($gb * 1024) type=expandable" | Set-Content -Encoding ascii $dp
diskpart /s $dp
$made = $LASTEXITCODE
Remove-Item $dp
if ($made -ne 0) { throw "diskpart failed" }
"$img holds $([int64]$gb * 1GB) bytes"
}
```

Formatting is NOT AUTOMATED YET (plangraph:AUTOOS-OUT-S6-INSTALLER). In the admin PowerShell, after `wsl --mount --vhd <img>
--bare`, run `sudo mkfs.ext4` only on a disk that was not there before, has the image's size (`lsblk -dnb -o NAME,SIZE`) and
on which `sudo wipefs -n` exits 0 and prints nothing; on any other answer stop. Then `wsl --unmount <img>`. An existing
image is never formatted: when the block below finds no ext4 in it, it is incomplete, so report it and leave it.

Then mount it and register the mount task (admin). The block looks at what is mounted before it trusts the task, mounts the
image itself and keeps the UUID of its file system in `<img>.uuid`. A disk on `/mnt/wsl/pgwork` with another UUID, without
the task or without `discard` makes it stop: unmount it (`wsl --unmount <its image>`) when no work runs, repeat. Not tested.

```powershell
& {
$ErrorActionPreference = "Stop"
$img = '<drive>:\wsl\pgwork.vhdx'
$arg = "--mount --vhd $img --name pgwork --options discard"
$fs = { "$(wsl -d Ubuntu-24.04 -u root --exec findmnt -n -o FSTYPE,UUID,OPTIONS --mountpoint /mnt/wsl/pgwork)" }
$key = { ("$args".Replace('"', '').Trim() -split ' +(?=--)' | Sort-Object) -join ' ' }   # options in any order
$task = Get-ScheduledTask -TaskName plangraph-work-disk -ErrorAction SilentlyContinue
$same = (& $key $task.Actions.Arguments) -eq (& $key $arg)
$live = & $fs
if ($live) {
  $known = (Test-Path "$img.uuid") -and (-split $live)[1] -eq (Get-Content "$img.uuid")   # it is this image
  if ($same -and $known -and $live -match '^ext4 +[0-9a-f-]{36} .*\bdiscard\b') { "mounted from $img, as the task does"; return }
  throw "a disk is on /mnt/wsl/pgwork: unmount it when no work runs, then repeat"
}
wsl --mount --vhd $img --name pgwork --options discard; if ($LASTEXITCODE -ne 0) { throw "wsl --mount $img failed" }
$uuid = if ((& $fs) -match '^ext4 +([0-9a-f-]{36}) .*\bdiscard\b') { $Matches[1] }   # one reading
if (-not $uuid) { throw "$img is not mounted as ext4 with discard" }
$uuid | Set-Content -Encoding ascii "$img.uuid"
if ($same) { "mounted again, task kept"; return }
$a = New-ScheduledTaskAction -Execute "wsl.exe" -Argument $arg
$t = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
$p = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -RunLevel Highest
Register-ScheduledTask -TaskName "plangraph-work-disk" -Action $a -Trigger $t -Principal $p -Force -ErrorAction Stop
Start-ScheduledTask -TaskName "plangraph-work-disk"
}
```

Read back: `wsl -d Ubuntu-24.04 --exec findmnt -n -o FSTYPE,OPTIONS /mnt/wsl/pgwork` prints `ext4` with `discard`;
`(Get-ScheduledTask -TaskName plangraph-work-disk).State` prints `Ready`. Then set `WORK_ROOT=/mnt/wsl/pgwork` and run the
L4 block: with the disk mounted it makes no image, it gives the new file system to the fleet user and creates the work
folders. `wsl --shutdown` detaches the disk: run the block again (or `Start-ScheduledTask -TaskName plangraph-work-disk`).

The host profile (linux.md L8) has one drive entry per `path`; a second one is rejected as listed twice. L8 writes the
entry for `$WORK_ROOT`: add the lines of these that it lacks, before `[checkouts]` (`ssd = true` only when `Media` was
`SSD`; `plangraph host-profile check <file>` rejects an unknown key), and run the L8 install command again:

```toml
ssd = true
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
if ($LASTEXITCODE -ne 0) { throw "tailscale up failed" }
& $ts ip -4
& $ts status
}
```

Proof: the status output shows the controller. Record this host's address for register.md.

## W5 systemd in WSL and keeping WSL running

Check: `wsl -d Ubuntu-24.04 -- systemctl is-system-running` prints `running` or `degraded`: skip this first block (it
shuts WSL down, so run it only when no work runs). It leaves one `systemd=true` under `[boot]` whether the section or the
line exists or not; a link stays a link. Keep the script on one line and free of double quotes.

```powershell
& {
$fix = @'
f=/etc/wsl.conf; touch $f && [ $(stat -Lc %h $f) = 1 ] && sed -i --follow-symlinks '/^[[:space:]]*systemd[[:space:]]*=/d' $f && { grep -q '^\[boot\]' $f || printf '\n[boot]\n' >> $f; } && sed -i --follow-symlinks '/^\[boot\]/a systemd=true' $f
'@
wsl -d Ubuntu-24.04 -u root --exec sh -c $fix
if ($LASTEXITCODE -ne 0) { throw "set systemd=true under [boot] in /etc/wsl.conf by hand (hard link or full disk)" }
wsl -d Ubuntu-24.04 --exec cat /etc/wsl.conf
wsl --shutdown
wsl -d Ubuntu-24.04 -- systemctl is-system-running   # running or degraded passes
}
```

The keep-alive task is its own step, also when systemd already runs. Check: the three read-backs below print `S4U`,
`MSFT_TaskBootTrigger` and `Running`. A task that only runs can be the old logon-only form: register it again.

WSL stops when its last process ends. This task keeps one process alive without a window, from computer start and without a
sign-in, and starts it again within 5 minutes when it ended. Logon type `S4U` runs it as the owner and stores no password.
Ubuntu then starts its own services (SSH, tailscaled, `fstab` mounts and, with lingering, the user units). Admin:

```powershell
$a = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\conhost.exe" -Argument "--headless $env:SystemRoot\System32\wsl.exe -d Ubuntu-24.04 --exec sleep infinity"
$t = @((New-ScheduledTaskTrigger -AtStartup),
  (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 5)))
$p = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType S4U -RunLevel Limited
$s = New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable
Stop-ScheduledTask -TaskName "plangraph-wsl-keepalive" -ErrorAction SilentlyContinue   # an old instance keeps its old form
Register-ScheduledTask -TaskName "plangraph-wsl-keepalive" -Action $a -Trigger $t -Principal $p -Settings $s -Force
Start-ScheduledTask -TaskName "plangraph-wsl-keepalive"
Start-Sleep 5
```

Read back: `(Get-ScheduledTask -TaskName plangraph-wsl-keepalive).Principal.LogonType` prints `S4U`;
`(Get-ScheduledTask -TaskName plangraph-wsl-keepalive).Triggers.CimClass.CimClassName` lists `MSFT_TaskBootTrigger`;
`(Get-ScheduledTask -TaskName plangraph-wsl-keepalive).State` prints `Running`; `wsl -l --running` lists
`Ubuntu-24.04`. Not tested: a real restart of the computer, and 10 minutes with the remote desktop session closed.

The task `plangraph-work-disk` (W3b) starts only at sign-in. To have its disk after a restart without one, give it these
triggers and principal with `-RunLevel Highest` (not tested), or use the image of linux.md L4, which Ubuntu mounts itself.

## W6 OpenSSH server with key login only (admin, operator's OK: firewall change)

The fleet reaches a WSL host through Windows SSH and `wsl.exe` (`ssh_target` plus `wsl_distro`
in the registry). The SSH account `<windows-user>` is the Windows user that owns the distribution.
W4 must be done first: the firewall rule names the Tailscale interface.

On a shared machine, and when `Add-WindowsCapability` fails with "source files could not be found",
skip W4 and W6 and take the way in over Ubuntu (Shared machine, rule 7).

`<controller-public-key>` is one line that the attended session on the controller supplies from
its `*.pub` file. It is a public key, not a secret; the private key never leaves the controller.

Check (skip when all pass): the proof at the end passes from the controller; in the admin PowerShell
`(Get-Service sshd).StartType` prints `Automatic`, `(Get-NetFirewallRule -Name OpenSSH-Server-In-TCP).Enabled` prints
`True` and that rule, piped to `Get-NetFirewallInterfaceFilter`, has `InterfaceAlias` `Tailscale`. Not tested.

Paste the block as a whole. Any error stops it before `sshd` starts. The order matters: the
firewall rule is limited to the tailnet and login is key-only before the first start.

```powershell
& {
$ErrorActionPreference = "Stop"
$key = "<controller-public-key>"; $cn = "<controller-name>"; $ca = "<controller-address>"
if ($key -notmatch '^(ssh-|ecdsa-)' -or "$cn $ca" -match '<') { throw "put the controller's key line, name and address into `$key, `$cn, `$ca" }
$user = $env:USERNAME.ToLower()
if (-not (Get-NetAdapter -Name "Tailscale" -ErrorAction SilentlyContinue)) { throw "no network adapter named Tailscale: do W4 first" }
Get-WindowsCapability -Online -Name OpenSSH.Server* | Add-WindowsCapability -Online | Out-Null

$rule = "OpenSSH-Server-In-TCP"
if (Get-NetFirewallRule -Name $rule -ErrorAction SilentlyContinue) {
  Set-NetFirewallRule -Name $rule -InterfaceAlias "Tailscale" -Profile Any -Enabled True -Action Allow -Direction Inbound -Protocol TCP -LocalPort 22 -ErrorAction Stop
} else {
  New-NetFirewallRule -Name $rule -DisplayName "OpenSSH Server" -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -InterfaceAlias "Tailscale" -Profile Any -ErrorAction Stop | Out-Null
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
$new = "# BEGIN plangraph`r`nPubkeyAuthentication yes`r`nPasswordAuthentication no`r`nKbdInteractiveAuthentication no`r`nAuthenticationMethods publickey`r`nAllowUsers `"$user`"`r`n# END plangraph`r`n"
Set-Content -Encoding ascii -NoNewline $conf ($new + $old)

$file = "$dir\administrators_authorized_keys"
if ((Test-Path $file) -and (Get-Content -Raw $file) -notmatch '\n$') { Add-Content -Encoding ascii $file "" }   # end the last line
if (-not (Test-Path $file) -or -not (Select-String -SimpleMatch -Quiet $key $file)) { Add-Content -Encoding ascii $file $key }
icacls $file /inheritance:r /grant "*S-1-5-32-544:F" /grant "*S-1-5-18:F" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "icacls failed on the key file: sshd was not started" }

& "$bin\ssh-keygen.exe" -A
if ($LASTEXITCODE -ne 0) { throw "ssh-keygen failed: sshd was not started" }
& "$bin\sshd.exe" -t
if ($LASTEXITCODE -ne 0) { throw "sshd_config is invalid: sshd was not started" }
$ts = (Get-NetIPAddress -InterfaceAlias "Tailscale" -AddressFamily IPv4).IPAddress
$eff = & "$bin\sshd.exe" -T -C "user=$user,host=$cn,addr=$ca,laddr=$ts,lport=22"   # as for the controller's login, Match applied
if (@($eff -match '^(passwordauthentication no|kbdinteractiveauthentication no|authenticationmethods publickey)$').Count -ne 3) {
  throw "this connection allows other logins: fix it, sshd was not (re)started" }
if ((Get-Service sshd).StartType -eq 'Disabled') { Set-Service sshd -StartupType Manual }   # Automatic only after the proof
Restart-Service sshd
& "$bin\ssh-keygen.exe" -lf "$dir\ssh_host_ed25519_key.pub"
}
```

The last line prints this host's key fingerprint. Every account and machine that connects (the controller session, and the
router's account where it sends tokens, register.md R2) records the host key itself, under the exact address it will use,
after comparing the fingerprint. For the router's account, run the block above again with its public key as `$key`.

```sh
f=$(mktemp); ssh-keyscan -t ed25519 '<address>' > "$f"; ssh-keygen -lf "$f"   # compare with the host's line
cat "$f" >> ~/.ssh/known_hosts; rm -f "$f"                                  # only when they match
```

Proof, from the controller: `ssh -o BatchMode=yes <windows-user>@<address> "wsl -d Ubuntu-24.04 --exec id -un"` prints
`<fleet-user>` (`Permission denied`: not an administrator, or `AllowUsers` names another one), and the password login of
linux.md L1b to `<windows-user>@<address>` is refused. Then run `Set-Service sshd -StartupType Automatic`; when it is not
refused, `Stop-Service sshd; Set-Service sshd -StartupType Disabled`. A native Linux host: linux.md L1b.

## W6b Two Tailscale clients: packet rules (Windows and Ubuntu both run it)

If Windows accepts the subnet route `<controller-lan>`, Ubuntu reaches the controller's LAN address through the Windows
tunnel, a tunnel in a tunnel: small requests work, SSH stalls in the key exchange, packets of 1200 bytes and more are lost.
`ufw deny out` is not enough, because `ufw` accepts established traffic before user rules. Inside Ubuntu, with `ufw` active,
add these lines to `/etc/ufw/before.rules`, right after `# End required lines`, unless they are there (edit in place):

```
-A ufw-before-output -o eth0 -d <controller-lan> -j DROP
-A ufw-before-input -i eth0 -s <controller-lan> -j DROP
```

```sh
sudo ufw reload && sudo systemctl restart tailscaled
sudo tailscale set --accept-routes   # only when the gateway is in <controller-lan>: then over tailscale0
```

Check (skip when all pass), and repeat for at least 3 minutes, because a wrong fix can hold for 2:

```sh
sudo iptables -S | grep -F '<controller-lan>'                      # both DROP rules, as loaded now
tailscale status | grep <controller>       # the connection shows a public address, not a LAN one
ping -M do -c 3 -s 1252 <controller-address>                       # 3 of 3
ip route get <gateway-ip>                                          # dev tailscale0
curl -s -o /dev/null -w '%{http_code}\n' <gateway-url>/models      # 401 or 200
```

## W7 power (admin)

While plugged in the machine must not sleep; on battery keep the owner's settings. A line that prints an error: the step
is not done, report it.

```powershell
powercfg /change standby-timeout-ac 0
powercfg /change hibernate-timeout-ac 0
powercfg /setacvalueindex SCHEME_CURRENT SUB_BUTTONS LIDACTION 0
powercfg /setactive SCHEME_CURRENT
```

## W8 scanner exclusions for build folders (admin, only with the owner's yes)

Ask for exactly this; without a yes skip it and report it as skipped. Done only when the lists show the folder and
both processes. Not tested. Builds run inside the WSL disk. Exclude the distribution's virtual disk folder and the WSL
processes, not the user's profile.

```powershell
& {
$found = @(Get-ChildItem HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss |
  ForEach-Object { Get-ItemProperty $_.PSPath } | Where-Object DistributionName -eq 'Ubuntu-24.04')
if ($found.Count -ne 1 -or -not $found[0].BasePath) { throw "distribution folder unknown, nothing excluded" }
$base = $found[0].BasePath -replace '^\\\\\?\\', ''
Add-MpPreference -ExclusionPath $base -ErrorAction Stop
Add-MpPreference -ExclusionProcess "vmmemWSL","wslhost.exe" -ErrorAction Stop
Get-MpPreference | Format-List ExclusionPath, ExclusionProcess
}
```

## Shared machine (several administrators or other users, class `restricted`)

Applies when other people use the computer or hold administrator rights. Every rule below adds
to the steps above; where it differs, it wins.

1. **No restart by the agent.** Never run `Restart-Computer` or `shutdown`, also not in W1. Where a step needs a restart,
   print `RESTART NEEDED: <step>` and stop. The owner restarts. After it, W1 passes its check (`wsl --status` succeeds).
2. **Memory is a third.** In W2 set `$class = 'restricted'` and `$div = 3`: memory is the memory in GB divided by 3, rounded
   down (128 GB give `memory=42GB`), unless the owner names another figure. Processors stay all, at priority `Idle` (W2b).
3. **Work image at most 400 GB.** In W3b set `$max = 400`, also when more is free; with the image block of linux.md L4
   keep `gb` at 400 or less. Read back: `wsl -d Ubuntu-24.04 --exec df -BG /mnt/wsl/pgwork` shows at most `400G`.
4. **The distribution is not on C:.** In W3 use `(Get-WorkDrive -NotC).Letter`. A distribution already on C: moves with
   `wsl --manage Ubuntu-24.04 --move <dir>` (`wsl --manage` needs WSL 2.5 or newer, check `wsl --version`), `<dir>`
   inside a `<d>:\wsl` with the rights of W3. Read back: the `BasePath` of W3 starts with `\\?\<d>:\wsl`, not `C:`.
   Then put the swap file on the same drive: in the W2 block set `$swapLine = "swapFile=<d>:\\wsl\\swap.vhdx"`
   (backslashes escaped as the `.wslconfig` format requires) and run W2 again. Read back: `Select-String swapFile
   $env:USERPROFILE\.wslconfig` prints `swapFile=<d>:\\wsl\\swap.vhdx`.
5. **W7 and W8 only after the owner's yes.** Ask once, in the block with the other admin steps;
   without a yes skip both and report them as skipped. W6 (SSH, firewall) keeps its own OK.
6. **No logins, tokens or keys before the owner decides about the other administrators.** An administrator of Windows
   can read every file in the distribution, including login state, token files and keys. Ask the owner first whether
   the other administrators are trusted. Until he answers, do not do the tailscale sign-in (W4), the SSH key (W6), the
   logins of linux.md L4 and L10, or the tokens of register.md R2; report them as waiting. If he declines, stop and
   report the host as not registered.
7. **The way in is over Ubuntu.** Windows SSH (W6) is only the second choice. Run Tailscale and the SSH server inside
   the distribution, with systemd on (W5): linux.md L1b, then W6b when Windows runs Tailscale too (tailscale sign-in
   and the key wait for rule 6). The host is then registered like a native Linux host (register.md R1 to R3):
   `ssh_target` is `<fleet-user>@<tailnet address of the distribution>`, no `wsl_distro`, host roles `worker wsl`. Read back: the L1b check passes, and
   from the controller `ssh -o BatchMode=yes <fleet-user>@<tailnet address> true` exits 0. W4 and W6 are then skipped.
8. **Tailscale on Windows serves every account** of the computer. Where it is installed, offer the owner two outbound
   block rules for the other accounts (admin, only with a yes; services stay exempt, so Tailscale and DNS keep working;
   local admins can remove the rules). The two ranges are the ones in the Tailscale documentation (IP address pool).
   The block holds one lock (a second run stops), adds both rules under new names, reads them back (`Enabled`, `Block`,
   `Outbound`, the owner's SID in the user filter) and only then removes the old ones. Done: it ends without error. Not tested.

```powershell
& {
$ErrorActionPreference = "Stop"
$lock = [Threading.Mutex]::new($false,'Global\plangraph-setup'); if (-not $lock.WaitOne(0)) { throw "another setup run holds it: stop" }
try {
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value   # the owner's account (top of this file)
$who = "D:(D;;CC;;;$sid)(D;;CC;;;SY)(D;;CC;;;LS)(D;;CC;;;NS)(D;;CC;;;SU)(A;;CC;;;BU)(A;;CC;;;AU)"
$common = @{ Group = 'Tailscale owner only'; Direction = 'Outbound'; Action = 'Block'; Profile = 'Any'; LocalUser = $who }
$run = Get-Date -Format yyyyMMddHHmmss
New-NetFirewallRule @common -Name "TailscaleOwnerOnly-Adapter-$run" -DisplayName 'Tailscale: block other users (adapter)' -InterfaceAlias 'Tailscale' | Out-Null
New-NetFirewallRule @common -Name "TailscaleOwnerOnly-Address-$run" -DisplayName 'Tailscale: block other users (addresses)' -RemoteAddress '<tailnet IPv4 range>','<tailnet IPv6 range>' | Out-Null
$ok = @(Get-NetFirewallRule -Name "TailscaleOwnerOnly-*-$run" | Where-Object {
  "$($_.Enabled) $($_.Action) $($_.Direction)" -eq 'True Block Outbound' -and ($_ | Get-NetFirewallSecurityFilter).LocalUser -like "*$sid*" })
if ($ok.Count -ne 2) { throw "the new rules do not read back: the old ones stay" }
Get-NetFirewallRule -Name 'TailscaleOwnerOnly-*' | Where-Object Name -notlike "*-$run" | Remove-NetFirewallRule
if (-not (Get-NetFirewallRule -Name 'TailscaleOwnerOnly-*' | Where-Object { "$($_.Enabled) $($_.Action)" -eq 'True Block' })) { throw "no blocking rule is left" }
} finally { $lock.ReleaseMutex() }
}
```
