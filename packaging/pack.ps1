<#
.SYNOPSIS
Makes all packages of the version in Cargo.toml.

.DESCRIPTION
What belongs to the release of a version is in dist\<version> then:

  lapis-<version>-x64-setup.exe      installs for the current user
  lapis-<version>-x64-portable.zip   keeps its data beside itself
  lapis-<version>-x64.zip            the program alone, for package managers
  lapis.json                         the manifest for scoop
  *.nupkg, releases.win.json         what the first two update themselves from
  SHA256SUMS.txt                     of the files above
  notes.md                           the text of the release

A preview, whose version is like 0.2.0-canary.12, has none for package
managers. What is new comes from CHANGELOG.md: from the part of the version, or
for a preview from the one that is not released yet.

It takes some minutes: the program is built once more, to be small.

An update from the version before is only small if the full .nupkg of that one
is in dist\updates. It is there when that version was packed here; otherwise it
has to be put there from its release. For a preview that is whatever version
comes before it, for any other the last that is no preview. lapis counts on
that: see Releases::lead in crates\lapis\src\engine\releases.rs.

.PARAMETER Version
In place of the one in Cargo.toml, which is as it was afterwards.

.PARAMETER Development
Packs the development build, under another name, to try updates out by hand.

.PARAMETER PackId
The name of the folder it is installed to. For tests.

.PARAMETER Output
In place of dist.
#>
#Requires -Version 7
[CmdletBinding()]
param(
    [semver] $Version,
    [switch] $Development,
    [string] $PackId = $(if ($Development) { 'FYWinds.Lapis.Dev' } else { 'FYWinds.Lapis' }),
    [string] $Output
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = Split-Path $PSScriptRoot
$repository = 'https://github.com/FYWinds/lapis'
if (-not $Output) { $Output = Join-Path $root 'dist' }
# .NET has a current directory of its own.
$Output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output)

# It is installed to %LOCALAPPDATA%\<id>, and removing it removes all of that
# folder. It must be none that something else is kept in.
# lapis has its data in "lapis", and its tools use names that begin like it.
$taken = 'velopack', 'Programs', 'Microsoft', 'Packages', 'Temp'
if ($PackId -match '^\W*lapis(\W|$)' -or $taken -contains $PackId.Trim(' .')) {
    throw "'$PackId' cannot be the id: uninstalling would delete %LOCALAPPDATA%\$PackId with the data in it."
}
if ($PackId -notmatch '^[A-Za-z0-9]+([.-][A-Za-z0-9]+)*$') {
    throw "'$PackId' is no id."
}

function Invoke-Tool([string] $name, [string[]] $arguments) {
    # What a tool says on its error stream is no error.
    $ErrorActionPreference = 'Continue'
    & $name @arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$name has failed: $LASTEXITCODE" }
}

function Find-Version([string] $file, [string] $pattern) {
    $text = [IO.File]::ReadAllText((Join-Path $root $file))
    $found = [regex]::Match($text, $pattern)
    if (-not $found.Success) { throw "There is no version in $file." }
    $found.Groups[1].Value
}

# What CHANGELOG.md has for a version.
function Find-Notes([semver] $version) {
    $text = [IO.File]::ReadAllText((Join-Path $root 'CHANGELOG.md')) -replace "`r"
    $title = [regex]::Escape($version) + ' - \d{4}-\d\d-\d\d'
    # To try something out, no version has to be written down.
    if ($version.PreReleaseLabel -or $Development) { $title = "(?:$title|未发布)" }
    $found = [regex]::Match($text, "(?ms)^## $title\n(.*?)(?=^## |\z)")
    if (-not $found.Success) { throw "CHANGELOG.md has no part '## $version - <date>'." }
    $notes = $found.Groups[1].Value.Trim()
    if (-not $notes -and -not $version.PreReleaseLabel) { throw "CHANGELOG.md says nothing of $version." }
    $notes
}

$inCargo = '(?s)(\[workspace\.package\].*?version = ")([^"]+)'
$asked = $Version
$version = [semver](Find-Version 'Cargo.toml' '(?s)\[workspace\.package\].*?version = "([^"]+)"')
if ($asked) { $version = $asked }
$isPreview = [bool] $version.PreReleaseLabel
$notes = Find-Notes $version
$library = Find-Version 'Cargo.lock' 'name = "velopack"\r?\nversion = "([^"]+)"'
$tool = Find-Version '.config\dotnet-tools.json' '(?s)"vpk".*?"version": "([^"]+)"'
if ($library -ne $tool) {
    throw "The program has velopack $library, but vpk is $tool. They have to be the same version."
}

$place = Join-Path $Output $version
$updates = Join-Path $Output 'updates'
$files = Join-Path $Output 'files'
$work = Join-Path $Output 'work'

# The full package of the version that what has changed is counted from.
function Find-Before {
    $packages = Get-ChildItem $updates -Filter "$PackId-*-full.nupkg" | ForEach-Object {
        $name = $_.Name.Substring($PackId.Length + 1) -replace '-full\.nupkg$'
        $its = $null
        if ([semver]::TryParse($name, [ref] $its)) { [pscustomobject]@{ Version = $its; File = $_ } }
    }
    $packages | Where-Object { $_.Version -lt $version -and ($isPreview -or -not $_.Version.PreReleaseLabel) } |
        Sort-Object Version | Select-Object -Last 1
}

Push-Location $root
$kept = @{}
try {
    if ($asked) {
        foreach ($name in 'Cargo.toml', 'Cargo.lock') {
            $path = Join-Path $root $name
            $kept[$path] = [IO.File]::ReadAllBytes($path)
        }
        $path = Join-Path $root 'Cargo.toml'
        $text = [regex]::new($inCargo).Replace([IO.File]::ReadAllText($path), "`${1}$version", 1)
        [IO.File]::WriteAllText($path, $text)
    }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    if ($Development) {
        Invoke-Tool cargo @('build', '-p', 'lapis', '--features', 'lapis/devtools')
        $built = Join-Path $target 'debug\lapis.exe'
    } else {
        # Not every computer has the C++ runtime of Visual Studio, and installing
        # it takes an administrator. In a folder of its own, as all of it is
        # built differently.
        $flags = 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'
        $ours = @{ $flags = "$([Environment]::GetEnvironmentVariable($flags)) -C target-feature=+crt-static".Trim() }
        # A cache may give out what was built with other settings. The variables
        # would win over what cargo is told below.
        'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'CARGO_BUILD_RUSTC_WRAPPER' | ForEach-Object { $ours[$_] = $null }
        $before = @{}
        foreach ($name in $ours.Keys) {
            $before[$name] = [Environment]::GetEnvironmentVariable($name)
            [Environment]::SetEnvironmentVariable($name, $ours[$name])
        }
        try {
            Invoke-Tool cargo @(
                'build', '-p', 'lapis', '--profile', 'dist', '--target', 'x86_64-pc-windows-msvc',
                '--config', "build.rustc-wrapper=''"
            )
        } finally {
            foreach ($name in $before.Keys) { [Environment]::SetEnvironmentVariable($name, $before[$name]) }
        }
        $built = Join-Path $target 'x86_64-pc-windows-msvc\dist\lapis.exe'
    }
    $program = [IO.File]::ReadAllBytes((Resolve-Path $built).ProviderPath)

    if ($Development) {
        # A program for the console gets a new one each time the updater starts
        # it. This field says which of the two it is.
        $header = [BitConverter]::ToInt32($program, 0x3C)
        $program[$header + 0x5C] = 2
    } else {
        $text = [Text.Encoding]::ASCII.GetString($program)
        if ($text.Contains('LAPIS_DEV_DATA')) { throw 'This is a development build.' }
        if ($text.Contains('VCRUNTIME140')) { throw 'It would need the C++ runtime of Visual Studio.' }
    }

    foreach ($folder in $place, $files, $work) {
        if (Test-Path $folder) { Remove-Item $folder -Recurse }
    }
    $null = New-Item $place, $files, $work, $updates -ItemType Directory -Force
    [IO.File]::WriteAllBytes((Join-Path $files 'lapis.exe'), $program)
    Copy-Item LICENSE (Join-Path $files 'LICENSE.txt')

    # vpk goes on from the highest version it finds, so it is shown only one.
    $before = Find-Before
    if ($before) { Copy-Item $before.File $work }
    Write-Host "What has changed is counted from: $($before ? $before.Version : 'nothing')"
    $changes = Join-Path $work 'changes.md'
    [IO.File]::WriteAllText($changes, "$notes`n")

    $arguments = @(
        'vpk', '--skip-updates', 'pack',
        '--packId', $PackId,
        '--packVersion', $version,
        '--packTitle', $(if ($Development) { 'lapis dev' } else { 'lapis' }),
        '--packAuthors', 'FYWinds',
        '--packDir', $files,
        '--mainExe', 'lapis.exe',
        '--icon', 'crates\lapis\assets\lapis.ico',
        '--runtime', 'win-x64',
        '--channel', 'win',
        # The one the program goes by itself: the taskbar would show it beside
        # its own shortcut otherwise. In one word, as vpk 1.3.39 does not
        # understand two values that are the same.
        "--aumid=$(if ($Development) { 'FYWinds.Lapis.Dev' } else { 'FYWinds.Lapis' })",
        '--outputDir', $work
    )
    if ($notes) { $arguments += '--releaseNotes', $changes }
    Invoke-Tool dotnet @('tool', 'restore')
    Invoke-Tool dotnet $arguments

    $name = "lapis-$version-x64"
    Copy-Item (Join-Path $work "$PackId-win-Setup.exe") (Join-Path $place "$name-setup.exe")
    Copy-Item (Join-Path $work "$PackId-win-Portable.zip") (Join-Path $place "$name-portable.zip")
    Copy-Item (Join-Path $work "$PackId-$version-*.nupkg"), (Join-Path $work 'releases.win.json') $place
    Copy-Item (Join-Path $work "$PackId-$version-full.nupkg") $updates

    if (-not $isPreview) {
        $zip = Join-Path $place "$name.zip"
        Compress-Archive (Join-Path $files '*') $zip -CompressionLevel Optimal
        $hash = [Security.Cryptography.SHA256]::Create().ComputeHash([IO.File]::ReadAllBytes($zip))
        $manifest = [ordered]@{
            version      = "$version"
            description  = 'A third-party desktop client for NetEase Cloud Music'
            homepage     = $repository
            license      = 'GPL-3.0-or-later'
            notes        = 'Your data is in %LOCALAPPDATA%\lapis. It stays there when lapis is uninstalled.'
            architecture = @{
                '64bit' = [ordered]@{
                    url  = "$repository/releases/download/v$version/$name.zip"
                    hash = [BitConverter]::ToString($hash).Replace('-', '').ToLowerInvariant()
                }
            }
            shortcuts    = @(, @('lapis.exe', 'lapis'))
            checkver     = 'github'
            autoupdate   = @{
                architecture = @{
                    '64bit' = @{ url = "$repository/releases/download/v`$version/lapis-`$version-x64.zip" }
                }
            }
        }
        # Without the mark at the beginning that Set-Content would write.
        [IO.File]::WriteAllText((Join-Path $place 'lapis.json'), ($manifest | ConvertTo-Json -Depth 5) + "`n")
    }

    $sums = Get-ChildItem $place -File | ForEach-Object { "$((Get-FileHash $_).Hash.ToLowerInvariant())  $($_.Name)" }
    [IO.File]::WriteAllText((Join-Path $place 'SHA256SUMS.txt'), ($sums -join "`n") + "`n")
    # lapis shows what is above the line.
    $download = @(
        '---', '',
        '| 下载 | 说明 |', '|---|---|',
        "| ``$name-setup.exe`` | 安装版，适合大多数人 |",
        "| ``$name-portable.zip`` | 便携版，解压即用，数据放在程序旁边 |", '',
        '其余文件供应用内更新和包管理器使用。校验值见 `SHA256SUMS.txt`，来源可以用 `gh attestation verify <文件> -R FYWinds/lapis` 核对。'
    )
    if ($isPreview) {
        $download += '', '这是 Canary 版本，主分支每次改动后自动发布，可能不稳定。安装后不能退回正式版，只能等下一个正式版。'
    }
    $text = (@($notes, '') + $download) -join "`n"
    [IO.File]::WriteAllText((Join-Path $place 'notes.md'), $text.TrimStart() + "`n")
    Remove-Item $files, $work -Recurse
} finally {
    foreach ($path in $kept.Keys) { [IO.File]::WriteAllBytes($path, $kept[$path]) }
    Pop-Location
}

Get-ChildItem $place | ForEach-Object { '{0,12:N0}  {1}' -f $_.Length, $_.Name }
"`nin $place"
