<#
.SYNOPSIS
Writes the text of a release: what has changed since the one before.

.DESCRIPTION
It goes to dist\<version>\notes.md. git-cliff makes it of the titles of the pull
requests, as cliff.toml says. Uses npx, and the history with its tags. GitHub
tells who made a change; it asks for GITHUB_TOKEN when that happens often.

.PARAMETER Before
The version before. Without one there is nothing to compare with.
#>
#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [semver] $Version,
    [string] $Before,
    [string] $Commit = 'HEAD'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path $PSScriptRoot)

$place = "dist/$Version"
$null = New-Item $place -ItemType Directory -Force
$notes = "$place/notes.md"
if (-not $Before) {
    $kind = if ($Version.PreReleaseLabel) { '首个 Canary 版本' } else { '首个正式版' }
    $all = "https://github.com/FYWinds/lapis/commits/v$Version"
    Set-Content $notes "$kind。`n`n[全部提交]($all)"
    return
}
# A version that is no preview has all that its previews had.
$passed = @(if (-not $Version.PreReleaseLabel) { '--ignore-tags', 'canary' })
# GitHub knows no HEAD of here.
$Commit = git rev-parse "$Commit^{commit}"
npx --yes git-cliff@2.14.2 @passed --tag "v$Version" --output $notes "v$Before..$Commit"
