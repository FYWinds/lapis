<#
.SYNOPSIS
Serves the output of pack.ps1 like the GitHub releases API.

.DESCRIPTION
Every folder in dist named after a version is served as a release. Set
LAPIS_DEV_RELEASES to the printed address to use it from a development build.
Press Ctrl+C to stop.

.PARAMETER Fault
Simulates a failure. For downloads of files matching -Of:
  cut      closes the connection halfway
  stall    stops sending halfway
  damage   changes one byte
  refuse   responds with 503
For all requests:
  missing  responds with 404, as for an unknown repository
  limit    responds with 403, as for an exceeded rate limit

.PARAMETER Of
Wildcard for the files affected by -Fault.

.PARAMETER KilobytesPerSecond
Limits the download speed. 0 means unlimited.
#>
#Requires -Version 7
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
    $releases = foreach ($release in $folders | Sort-Object { [semver] $_.Name } -Descending) {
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
    # GitHub redirects downloads to another server.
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
        # Ctrl+C does not interrupt AcceptTcpClient.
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
