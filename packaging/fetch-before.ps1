<#
.SYNOPSIS
Downloads the full package of the previous version.

.DESCRIPTION
pack.ps1 needs it to build a delta package. Saves it to dist\updates and outputs
the version number, or nothing for the first release. Requires gh.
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
# lapis would not offer it as an update.
if ($stable -and $Version -le $stable) {
    throw "$stable is already released. Increase the version in Cargo.toml."
}
$before = $released | Where-Object { $_ -lt $Version -and ($Version.PreReleaseLabel -or -not $_.PreReleaseLabel) } |
    Sort-Object | Select-Object -Last 1
if (-not $before) {
    Write-Host 'There is no previous version.'
    return
}
Write-Host "Previous version: $before"
$null = New-Item dist/updates -ItemType Directory -Force
gh release download "v$before" --pattern '*-full.nupkg' --dir dist/updates --clobber
"$before"
