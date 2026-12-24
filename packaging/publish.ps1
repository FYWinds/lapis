<#
.SYNOPSIS
Releases on GitHub what pack.ps1 and notes.ps1 have made of a version.

.DESCRIPTION
Nobody sees the release before all of its files are there. After a preview, those
that are older than the last few are removed with their tags. Uses gh.

.PARAMETER Commit
What the version was made from.

.PARAMETER Keep
How many previews stay. lapis looks at no more than 50 releases.
#>
#Requires -Version 7.4
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [semver] $Version,
    [Parameter(Mandatory)] [string] $Commit,
    [int] $Keep = 20
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Split-Path $PSScriptRoot)

$isPreview = [bool] $Version.PreReleaseLabel
$tag = "v$Version"
$place = "dist/$Version"
$files = Get-ChildItem $place -File | Where-Object Name -NE 'notes.md'

$releases = gh release list --limit 100 --json 'tagName,isDraft' | ConvertFrom-Json
if ($releases | Where-Object { $_.isDraft -and $_.tagName -eq $tag }) {
    # From a try that did not get to its end.
    gh release delete $tag --yes
}
$kind = @(if ($isPreview) { '--prerelease' })
gh release create $tag @files --draft @kind --title "v$Version" --notes-file "$place/notes.md" --target $Commit
gh release edit $tag --draft=false

if ($isPreview) {
    $previews = $releases | Where-Object { -not $_.isDraft -and $_.tagName -match '^v.+-canary\.' } | ForEach-Object {
        [semver] $_.tagName.TrimStart('v')
    }
    # The new one is not among them.
    $previews | Sort-Object -Descending | Select-Object -Skip ($Keep - 1) | ForEach-Object {
        Write-Host "Removing $_"
        gh release delete "v$_" --cleanup-tag --yes
    }
}
