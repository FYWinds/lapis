<#
.SYNOPSIS
Generates the release notes of a version.

.DESCRIPTION
Writes dist\<version>\notes.md. git-cliff generates it from the pull request
titles, configured in cliff.toml. Requires npx and the full Git history with tags.
Authors come from the GitHub API; set GITHUB_TOKEN to avoid its rate limit.

.PARAMETER Before
The previous version. Omit it for the first release.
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
# The notes of a stable version include the changes of its previews.
$passed = @(if (-not $Version.PreReleaseLabel) { '--ignore-tags', 'canary' })
# git-cliff passes it to the GitHub API, which needs a commit hash.
$Commit = git rev-parse "$Commit^{commit}"
npx --yes git-cliff@2.14.2 @passed --tag "v$Version" --output $notes "v$Before..$Commit"
