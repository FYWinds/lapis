<#
.SYNOPSIS
Answers like GitHub does for the releases that pack.ps1 has made.

.DESCRIPTION
Every folder in dist that is named after a version is a release. A development
build asks here when LAPIS_DEV_RELEASES is set to the address that is printed.
Ends with Ctrl+C.

.PARAMETER Fault
What goes wrong with the files that are named like Of:
  cut      the connection ends half way
  stall    nothing more comes half way
  damage   one byte is another one
  refuse   the server has an error
or with everything:
  missing  there is no such repository
  limit    too much was asked for

.PARAMETER KilobytesPerSecond
How fast files come. 0 for no limit.
#>
#Requires -Version 5.1
[CmdletBinding()]
param(
    [string] $Folder = (Join-Path (Split-Path $PSScriptRoot) 'dist'),
    [int] $Port = 8765,
    [ValidateSet('none', 'cut', 'stall', 'damage', 'refuse', 'missing', 'limit')]
    [string] $Fault = 'none',
    [string] $Of = '*.nupkg',
    [int] $KilobytesPerSecond = 0
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Folder = (Resolve-Path -LiteralPath $Folder).ProviderPath
$address = "http://127.0.0.1:$Port"

function Get-Releases {
    $folders = Get-ChildItem $Folder -Directory | Where-Object Name -Match '^\d+\.\d+\.\d+'
    $releases = foreach ($release in $folders | Sort-Object { [version]($_.Name -replace '-.*') } -Descending) {
        $notes = Join-Path $release.FullName 'notes.md'
        [ordered]@{
            tag_name     = "v$($release.Name)"
            name         = $release.Name
            draft        = $false
            prerelease   = $release.Name.Contains('-')
            published_at = $release.LastWriteTimeUtc.ToString('yyyy-MM-ddTHH:mm:ssZ')
            body         = if (Test-Path $notes) { [IO.File]::ReadAllText($notes) } else { '' }
            assets       = @(Get-ChildItem $release.FullName -File | ForEach-Object {
                    [ordered]@{
                        name                 = $_.Name
                        size                 = $_.Length
                        browser_download_url = "$address/FYWinds/lapis/releases/download/v$($release.Name)/$($_.Name)"
                    }
                })
        }
    }
    ConvertTo-Json @($releases) -Depth 5
}

function Send-Head($stream, [string] $status, [long] $length, [string[]] $more) {
    $lines = @("HTTP/1.1 $status", "Content-Length: $length", 'Connection: close') + $more
    $head = [Text.Encoding]::ASCII.GetBytes(($lines -join "`r`n") + "`r`n`r`n")
    $stream.Write($head, 0, $head.Length)
}

function Send-Text($stream, [string] $status, [string] $text) {
    $body = [Text.Encoding]::UTF8.GetBytes($text)
    Send-Head $stream $status $body.Length @('Content-Type: application/json; charset=utf-8')
    $stream.Write($body, 0, $body.Length)
}

function Send-File($stream, [string] $path) {
    $broken = if ((Split-Path $path -Leaf) -like $Of) { $Fault } else { 'none' }
    if ($broken -eq 'refuse') { return Send-Text $stream '503 Service Unavailable' '{}' }
    $file = [IO.File]::OpenRead($path)
    try {
        Send-Head $stream '200 OK' $file.Length @('Content-Type: application/octet-stream')
        $half = [long]($file.Length / 2)
        $piece = [byte[]]::new($(if ($KilobytesPerSecond) { 102 * $KilobytesPerSecond } else { 256KB }))
        while (($count = $file.Read($piece, 0, $piece.Length)) -gt 0) {
            if ($file.Position -gt $half) {
                if ($broken -eq 'cut') { return }
                if ($broken -eq 'stall') { return Start-Sleep 20 }
                if ($broken -eq 'damage') { $piece[0] = $piece[0] -bxor 1; $broken = 'none' }
            }
            $stream.Write($piece, 0, $count)
            if ($KilobytesPerSecond) { Start-Sleep -Milliseconds 100 }
        }
    } finally {
        $file.Dispose()
    }
}

function Answer($stream) {
    $reader = [IO.StreamReader]::new($stream, [Text.Encoding]::ASCII, $false, 1024, $true)
    $request = $reader.ReadLine()
    while ($reader.ReadLine()) {}
    if (-not $request) { return }
    Write-Host $request
    $path = [Uri]::UnescapeDataString(($request -split ' ')[1] -replace '\?.*')
    if ($Fault -eq 'missing') { return Send-Text $stream '404 Not Found' '{"message":"Not Found"}' }
    if ($Fault -eq 'limit') { return Send-Text $stream '403 Forbidden' '{"message":"API rate limit exceeded"}' }
    if ($path -match '^/repos/[^/]+/[^/]+/releases$') { return Send-Text $stream '200 OK' (Get-Releases) }
    # The files are on another server than their addresses say.
    if ($path -match '^/[^/]+/[^/]+/releases/download/v([^/\\]+)/([^/\\]+)$') {
        return Send-Head $stream '302 Found' 0 @("Location: $address/files/$($Matches[1])/$($Matches[2])")
    }
    if ($path -match '^/files/([^/\\]+)/([^/\\]+)$') {
        $file = Join-Path (Join-Path $Folder $Matches[1]) $Matches[2]
        if (Test-Path $file) { return Send-File $stream $file }
    }
    Send-Text $stream '404 Not Found' '{"message":"Not Found"}'
}

$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $Port)
$listener.Start()
Write-Host "LAPIS_DEV_RELEASES=$address"
try {
    while ($true) {
        # Waiting for it at once could not be ended with Ctrl+C.
        while (-not $listener.Pending()) { Start-Sleep -Milliseconds 20 }
        $client = $listener.AcceptTcpClient()
        try {
            Answer $client.GetStream()
        } catch [IO.IOException], [Management.Automation.MethodInvocationException] {
            Write-Host "  $($_.Exception.Message)"
        } finally {
            $client.Dispose()
        }
    }
} finally {
    $listener.Stop()
}
