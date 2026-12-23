<#
.SYNOPSIS
Gets the full package that what has changed in a version is counted from.

.DESCRIPTION
It is put where pack.ps1 looks for it, and which version it is comes out. Uses
gh, and is for a computer that has not packed the version before.
#>
#Requires -Version 7.4
[CmdletBinding()]
param([Parameter(Mandatory)] [semver] $Version)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path $PSScriptRoot)

$released = gh release list --exclude-drafts --limit 100 --json tagName | ConvertFrom-Json | ForEach-Object {
    $its = $null
    if ([semver]::TryParse($_.tagName.TrimStart('v'), [ref] $its)) { $its }
}
$stable = $released | Where-Object { -not $_.PreReleaseLabel } | Sort-Object | Select-Object -Last 1
# Nobody would be offered it.
if ($stable -and $Version -le $stable) {
    throw "$stable is released already. The version in Cargo.toml has to be a higher one than $Version."
}
$before = $released | Where-Object { $_ -lt $Version -and ($Version.PreReleaseLabel -or -not $_.PreReleaseLabel) } |
    Sort-Object | Select-Object -Last 1
if (-not $before) {
    Write-Host 'There is no version before.'
    return
}
Write-Host "The version before is $before."
$null = New-Item dist/updates -ItemType Directory -Force
gh release download "v$before" --pattern '*-full.nupkg' --dir dist/updates --clobber
"$before"
