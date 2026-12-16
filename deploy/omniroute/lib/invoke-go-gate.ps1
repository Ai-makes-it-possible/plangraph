<#
.SYNOPSIS
  Call the fleet rule D-825 Rust GO verifier from PowerShell.

.DESCRIPTION
  apply.ps1, apply-capability-overrides.ps1 and compact-graphs.ps1 all gate a live
  gateway or live store change behind -Go <ref> / -GoSha <sha>. This front end
  runs plangraph omniroute-go verify-ref and returns its result to the caller.

  The reference must not only look like a judge GO but name something that EXISTS: a
  line with that exact id in the routing decisions log (AUTOOS_DECISIONS_LOG, else
  AUTOOS_ROUTING_DIR/docs/decisions-log.md and .../DECISIONS.md), the same in
  QUESTIONS.md / ANSWERS.md for an OS-<n> item, or a worker record
  (AUTOOS_WORKERS_DIR/<id>.json, else logs/workers and logs/agents under -Root) for a
  judge run id. An absent id AND an unreadable source both refuse; -GoOffline is the
  operator's declared exception, which waives the lookup only (-GoSha is still verified)
  and logs 'GO-OFFLINE: <ref> unverified'.

  Returns [pscustomobject]{ Code, Out, Err }: Code 0 clears the bar, anything else is a
  refusal. Out holds the line to print BEFORE the caller's own 'GO: <ref> sha=<sha>'
  (empty unless offline waived the lookup), Err the refusal text for stderr. It never
  exits the caller and never writes anything itself, so each gate keeps its own voice.

.EXAMPLE
  $v = & (Join-Path $PSScriptRoot 'invoke-go-gate.ps1') -Tool apply.ps1 -Ref $Go -Root $Root -Offline:$GoOffline
  foreach ($l in $v.Err) { [Console]::Error.WriteLine($l) }
  if ($v.Code -ne 0) { exit 2 }
  foreach ($l in $v.Out) { Write-Host $l }
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Tool,
    [Parameter(Mandatory)][string]$Ref,
    [string]$Root = '',
    [switch]$Offline
)

Set-StrictMode -Version Latest
# 'Continue': 5.1 turns a native command's stderr into a terminating error under Stop,
# and the refusal this call is made to produce is written to stderr.
$ErrorActionPreference = 'Continue'

if (-not $Root) {
    # Two trees up from deploy/omniroute, three from infra/mcp-servers/scripts:
    # the caller knows its own layout, so it passes -Root. Falling back to the gate's
    # checkout keeps a caller from silently verifying against no tree at all.
    $Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
}

$application = Get-Command plangraph -CommandType Application -ErrorAction SilentlyContinue |
    Select-Object -First 1
if (-not $application) {
    return [pscustomobject]@{
        Code = 2
        Out = @()
        Err = @("$Tool`: cannot verify -Go '$Ref' without the plangraph executable (fleet rule D-825).")
    }
}

$gateArgs = @('omniroute-go', 'verify-ref', '--tool', $Tool, '--ref', $Ref,
              '--root', $Root, '--flag-style', 'ps')
$expected = 'GO-VERIFIED'
if ($Offline) {
    $gateArgs += '--offline'
    $expected = "GO-OFFLINE: $Ref unverified"
}
$captured = & $application.Source @gateArgs 2>&1
$code = $LASTEXITCODE
$outLines = @()
$errLines = @()
foreach ($line in $captured) {
    if ($line -is [System.Management.Automation.ErrorRecord]) {
        $errLines += "$($line.Exception.Message)"
    }
    else { $outLines += "$line" }
}
if ($code -eq 0 -and ($outLines.Count -ne 1 -or $outLines[0] -cne $expected)) {
    $code = 2
    $errLines += "$Tool`: GO verifier returned no matching proof."
}
if (-not $Offline -or $code -ne 0) { $outLines = @() }
[pscustomobject]@{ Code = $code; Out = $outLines; Err = $errLines }
