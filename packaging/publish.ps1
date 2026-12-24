<#
.SYNOPSIS
Publishes the output of pack.ps1 and notes.ps1 as a GitHub release.

.DESCRIPTION
Creates a draft, uploads all files and then publishes it. After publishing a
preview, deletes old previews and their tags. Requires gh.

.PARAMETER Commit
The commit the version was built from.

.PARAMETER Keep
Number of previews to keep. lapis only reads the latest 50 releases.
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
# Drafts left over from failed or canceled runs. Only one preview is published at a
# time, so every draft of a preview is one.
$releases | Where-Object {
    $_.isDraft -and ($_.tagName -eq $tag -or ($isPreview -and $_.tagName -match '-canary\.'))
} | ForEach-Object { gh release delete $_.tagName --yes }
$kind = @(if ($isPreview) { '--prerelease' })
gh release create $tag @files --draft @kind --title "v$Version" --notes-file "$place/notes.md" --target $Commit
gh release edit $tag --draft=false

if ($isPreview) {
    $previews = $releases | Where-Object { -not $_.isDraft -and $_.tagName -match '^v.+-canary\.' } | ForEach-Object {
        [semver] $_.tagName.TrimStart('v')
    }
    # The list was read before the new release was created.
    $previews | Sort-Object -Descending | Select-Object -Skip ($Keep - 1) | ForEach-Object {
        Write-Host "Removing $_"
        gh release delete "v$_" --cleanup-tag --yes
    }
}
