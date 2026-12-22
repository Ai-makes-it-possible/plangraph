# Windows part (Windows 11 with WSL2)

## Contents

W1 WSL features, W2 `.wslconfig`, W3 Ubuntu, W4 tailscale, W5 systemd and keep-alive,
W6 OpenSSH server, W7 power, W8 scanner exclusions.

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

## W2 `.wslconfig` (leave room for the user)

Check: `Get-Content $env:USERPROFILE\.wslconfig`. Keep an existing file unless its limits are wrong.
Memory: installed RAM minus 8 GB (minus 16 GB from 64 GB up). Processors: all but two.

```powershell
$cfg = "$env:USERPROFILE\.wslconfig"
$ram = [math]::Floor((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
$reserve = if ($ram -ge 64) { 16 } else { 8 }
$cpu = [Environment]::ProcessorCount
if (Test-Path $cfg) { Copy-Item $cfg "$cfg.bak-$(Get-Date -Format yyyyMMddHHmm)" }
@"
[wsl2]
memory=$($ram - $reserve)GB
processors=$([Math]::Max(2, $cpu - 2))
swap=8GB

[experimental]
autoMemoryReclaim=gradual
sparseVhd=true
"@ | Set-Content -Encoding ascii $cfg
wsl --shutdown
```

A machine with under 16 GB RAM is not worth registering as a writer host.

## W3 Ubuntu

```powershell
$have = (wsl -l -q) -replace "`0","" | ForEach-Object { $_.Trim() }
if ($have -notcontains "Ubuntu-24.04") { wsl --install -d Ubuntu-24.04 }
wsl -l -v
wsl --set-default Ubuntu-24.04
```

The first start asks for the Linux user name and password: use `<fleet-user>` (operator).
Proof: `wsl -l -v` lists exactly `Ubuntu-24.04` with version 2.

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
