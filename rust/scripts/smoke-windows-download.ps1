[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Staged
)
# Only for the artifact produced by this run, not an arbitrary external ZIP.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows) { throw 'Native Windows runner required.' }
. (Join-Path $PSScriptRoot 'test-headless-flag.ps1')
$packageRoot = (Resolve-Path -LiteralPath $Package).Path
$stageRoot = (Resolve-Path -LiteralPath $Staged).Path
if ($packageRoot -eq $stageRoot) { throw 'Readback must not use the staging directory.' }
function Inventory([string]$Root) {
    $items = @(Get-ChildItem -LiteralPath $Root -Recurse -Force)
    foreach ($item in $items) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected link in package.' }
        if ($item.PSIsContainer) { continue }
        $relative = [IO.Path]::GetRelativePath($Root, $item.FullName).Replace('\','/')
        $hash = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $relative"
    }
}
$expected = @(Inventory $stageRoot | Sort-Object -CaseSensitive)
$actual = @(Inventory $packageRoot | Sort-Object -CaseSensitive)
if (-not $actual.Count -or @(Compare-Object $actual $expected -CaseSensitive).Count) { throw 'Published payload differs from the verified staging tree.' }
$payload = @($actual | Where-Object { $_ -cnotmatch '  SHA256SUMS$' })
$manifest = @([IO.File]::ReadAllLines((Join-Path $packageRoot 'SHA256SUMS')) | Sort-Object -CaseSensitive)
if ($manifest.Count -ne $payload.Count -or @(Compare-Object $payload $manifest -CaseSensitive).Count) { throw 'Published file manifest mismatch.' }
$exe = Join-Path $packageRoot 'lap-auto.exe'
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('lap-published-' + [Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($scratch) | Out-Null
try {
    if ($env:GITHUB_SHA -notmatch '^[0-9a-f]{40}$') { throw 'Expected a full GitHub commit identity.' }
    foreach ($flag in @("--check-build=$($env:GITHUB_SHA)",'--check-config','--check-sdk-repair','--check-diagnostics','--check-local','--check-game-routine','--check-expeditions','--check-field-ocr')) {
        Test-HeadlessFlag -Flag $flag -ExecutablePath $exe -Sandbox $scratch -NoExternalPrograms
    }
} finally {
    # Never remove the readback or a real user's profile.
    Remove-Item -LiteralPath $scratch -Recurse -Force
}
Write-Host "PASS exact published Windows package: $($payload.Count) files, SDK dependency repair fixture, private log rotation, local planner, modeled actions and RU/EN OCR."
