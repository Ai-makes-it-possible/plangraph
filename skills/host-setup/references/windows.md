# Windows part (Windows 11 with WSL2)

## Contents

W1 WSL features, W2 `.wslconfig`, W3 Ubuntu, W4 tailscale, W5 systemd and keep-alive,
W6 OpenSSH server, W7 power, W8 scanner exclusions.

Not tested on a fresh machine. "Admin" blocks run in an elevated PowerShell (operator: block 1
and, after the restart, the rest). Every block can be repeated. The Claude Code session on
Windows may run the non-elevated checks itself. Placeholders: `<host-id>`, `<fleet-user>`,
`<controller-public-key>` (one public key line from the controller session).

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
if (-not ((wsl -l -q) -replace "`0","" | Select-String '^Ubuntu')) { wsl --install -d Ubuntu-24.04 }
wsl -l -v
wsl --set-default Ubuntu-24.04
```

The first start asks for the Linux user name and password: use `<fleet-user>` (operator).

## W4 tailscale (on Windows, operator signs in)

```powershell
if (-not (Get-Command tailscale -ErrorAction SilentlyContinue)) { winget install -e --id tailscale.tailscale }
tailscale up
tailscale ip -4
```

Proof: `tailscale status` shows the controller. Record this host's address for register.md.

## W5 systemd in WSL and keeping WSL running

```powershell
wsl -d Ubuntu-24.04 -u root -- sh -c "grep -qs '^systemd=true' /etc/wsl.conf || printf '[boot]\nsystemd=true\n' >> /etc/wsl.conf"
wsl --shutdown
wsl -d Ubuntu-24.04 -- systemctl is-system-running
```

`running` or `degraded` passes. If `/etc/wsl.conf` already has a `[boot]` section without
systemd, add the line inside it by hand.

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

## W6 OpenSSH server with key login only (admin)

The fleet reaches a WSL host through Windows SSH and `wsl.exe` (`ssh_target` plus `wsl_distro`
in the registry). The SSH account must be the Windows user that owns the distribution.

```powershell
Get-WindowsCapability -Online -Name OpenSSH.Server* | Add-WindowsCapability -Online
Set-Service sshd -StartupType Automatic
Start-Service sshd
$key = "<controller-public-key>"
$admin = ([Security.Principal.WindowsIdentity]::GetCurrent().Groups.Value -contains "S-1-5-32-544")
$file = if ($admin) { "$env:ProgramData\ssh\administrators_authorized_keys" } else { "$env:USERPROFILE\.ssh\authorized_keys" }
New-Item -ItemType Directory -Force (Split-Path $file) | Out-Null
if (-not (Test-Path $file) -or -not (Select-String -SimpleMatch -Quiet $key $file)) { Add-Content -Encoding ascii $file $key }
if ($admin) { icacls $file /inheritance:r /grant "*S-1-5-32-544:F" /grant "*S-1-5-18:F" }
$conf = "$env:ProgramData\ssh\sshd_config"
Copy-Item $conf "$conf.bak-$(Get-Date -Format yyyyMMddHHmm)"
(Get-Content $conf) -replace '^#?\s*PasswordAuthentication .*', 'PasswordAuthentication no' | Set-Content -Encoding ascii $conf
Restart-Service sshd
```

Limit the firewall rule to the tailnet (admin, operator's OK: firewall change):

```powershell
Set-NetFirewallRule -Name OpenSSH-Server-In-TCP -InterfaceAlias "Tailscale"
```

Proof, from the controller: `ssh -o BatchMode=yes <fleet-user>@<address> "wsl -d Ubuntu-24.04 -- id -un"`.
Fails: `Permission denied` means the key is in the wrong file for an administrator account.
On a native Linux host instead: `sudo apt-get install -y openssh-server`, add the key to the
fleet account, set `PasswordAuthentication no`.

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
Add-MpPreference -ExclusionPath $base
Add-MpPreference -ExclusionProcess "vmmemWSL","wslhost.exe"
(Get-MpPreference).ExclusionPath
```
