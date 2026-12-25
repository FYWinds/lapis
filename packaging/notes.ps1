<#
.SYNOPSIS
Generates the release notes of a version.

.DESCRIPTION
Writes dist\<version>\notes.md. git-cliff generates it from the pull request
titles, configured in cliff.toml. Requires npx and the full Git history with tags.
Authors come from the GitHub API; set GITHUB_TOKEN to avoid its rate limit.

.PARAMETER Before
The previous version.
#>
#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [semver] $Version,
    [Parameter(Mandatory)] [semver] $Before,
    [string] $Commit = 'HEAD'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path $PSScriptRoot)

$place = "dist/$Version"
$null = New-Item $place -ItemType Directory -Force
$notes = "$place/notes.md"
# The notes of a stable version include the changes of its previews.
$passed = @(if (-not $Version.PreReleaseLabel) { '--ignore-tags', 'canary' })
# git-cliff passes it to the GitHub API, which needs a commit hash.
$Commit = git rev-parse "$Commit^{commit}"
# Read by cliff.toml.
$env:NOTES_BEFORE = "v$Before"
npx --yes git-cliff@2.14.2 @passed --tag "v$Version" --output $notes "v$Before..$Commit"
