<#
Build-time only: smoke-test a native LAP-auto executable without credentials or
device/network access, then stage the executable, documentation and hashes.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Executable,
    [Parameter(Mandatory = $true)][string]$OutputDirectory,
    [string]$MultiChecker
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$exe = (Resolve-Path -LiteralPath $Executable).Path
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw 'The compiled executable does not exist.'
}
if ($MultiChecker) {
    $checker = (Resolve-Path -LiteralPath $MultiChecker).Path
    if (-not (Test-Path -LiteralPath $checker -PathType Leaf)) { throw 'Offline checker executable is missing.' }
} else { $checker = $null }
if (Test-Path -LiteralPath $out) {
    throw 'Refusing to overwrite an existing package directory.'
}
$smokeDir = Join-Path ([System.IO.Path]::GetTempPath()) ('lap-auto-rust-smoke-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $smokeDir | Out-Null

function Test-HeadlessFlag(
    [string]$Flag,
    [string]$ExecutablePath = $exe,
    [string]$Sandbox = $smokeDir,
    [switch]$NoExternalPrograms
) {
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $ExecutablePath
    $psi.WorkingDirectory = $Sandbox
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    # Carry only native OS essentials. In particular do not inherit real
    # Telegram tokens, account data, app configuration, or runtime settings.
    $psi.Environment.Clear()
    foreach ($key in @('PATH', 'SystemRoot', 'WINDIR', 'COMSPEC', 'PATHEXT', 'LANG', 'LC_ALL', 'LC_CTYPE')) {
        $value = [Environment]::GetEnvironmentVariable($key)
        if ($null -ne $value) {
            $psi.Environment[$key] = $value
        }
    }
    foreach ($key in @('HOME', 'USERPROFILE', 'XDG_CONFIG_HOME', 'APPDATA', 'LOCALAPPDATA', 'TEMP', 'TMP', 'TMPDIR')) {
        $psi.Environment[$key] = $Sandbox
    }
    if ($NoExternalPrograms) {
        # The diagnostic fixture must not consult installed SDKs, tools in
        # the runner's PATH, or any of the runner's real profile directories.
        # Windows can still load its normal system DLLs.
        $psi.Environment['PATH'] = $Sandbox
    }
    $psi.ArgumentList.Add($Flag)
    $proc = [System.Diagnostics.Process]::Start($psi)
    try {
        $stdout = $proc.StandardOutput.ReadToEndAsync()
        $stderr = $proc.StandardError.ReadToEndAsync()
        if (-not $proc.WaitForExit(30000)) {
            $proc.Kill($true)
            $proc.WaitForExit()
            throw "Headless smoke test timed out: $Flag"
        }
        $output = $stdout.GetAwaiter().GetResult() + $stderr.GetAwaiter().GetResult()
        if ($proc.ExitCode -ne 0) {
            throw "Headless smoke test failed: $Flag (exit $($proc.ExitCode))"
        }
        # The Windows GUI subsystem can legitimately have no attached console;
        # verify termination and status without requiring stdout on that target.
        if ($output -match 'panicked at|stack backtrace:') {
            throw "Unexpected panic during headless smoke test: $Flag"
        }
        Write-Host "PASS native $Flag"
    } finally {
        $proc.Dispose()
    }
}

try {
    Test-HeadlessFlag '--help'
    Test-HeadlessFlag '--check-config'
    if ($checker) { Test-HeadlessFlag '--help' $checker }
    if ($IsWindows) {
        # Conditional on the new Windows local planner/lifecycle implementation.
        Test-HeadlessFlag '--check-local'
        Test-HeadlessFlag '--check-game-routine'
        # Run the *release* diagnostic entrypoint from a separate portable
        # copy with a spaced path. It must create/read back only its own
        # bounded mock diagnostics and return success without an Android
        # process or network; a GUI subsystem need not print anything.
        $portable = Join-Path $smokeDir 'portable diagnostic fixture'
        New-Item -ItemType Directory -Path $portable | Out-Null
        $portableExe = Join-Path $portable ([IO.Path]::GetFileName($exe))
        Copy-Item -LiteralPath $exe -Destination $portableExe
        Test-HeadlessFlag -Flag '--check-diagnostics' -ExecutablePath $portableExe -Sandbox $portable -NoExternalPrograms
    }
} finally {
    # Delete only the uniquely created empty-config sandbox, not user data.
    Remove-Item -LiteralPath $smokeDir -Recurse -Force
}

[System.IO.Directory]::CreateDirectory($out) | Out-Null
[System.IO.Directory]::CreateDirectory((Join-Path $out 'docs')) | Out-Null
$binName = [System.IO.Path]::GetFileName($exe)
Copy-Item -LiteralPath $exe -Destination (Join-Path $out $binName)
# Public package docs only. Keep the links introduced by the local lab and
# evidence matrix working in every native ZIP (Windows and both Linux ABIs).
$packageDocs = @(
    'README.md'
    'docs/RUST-RUNTIME.md'
    'docs/SAAS-ARCHITECTURE.md'
    'docs/MULTI-RUNTIME.md'
    'docs/GAMEPLAY.md'
    'docs/AUTOMATION.md'
    'docs/RESOURCE-SOURCES.md'
)
[System.IO.Directory]::CreateDirectory((Join-Path $out 'docs/gameplay')) | Out-Null
$packageDocs += @(Get-ChildItem -LiteralPath (Join-Path $repo 'docs/gameplay') -File -Filter '*.md' | ForEach-Object { 'docs/gameplay/' + $_.Name })
foreach ($doc in $packageDocs) {
    Copy-Item -LiteralPath (Join-Path $repo $doc) -Destination (Join-Path $out $doc)
}
$files = @($binName) + $packageDocs
if ($checker) {
    $checkerName = [IO.Path]::GetFileName($checker)
    Copy-Item -LiteralPath $checker -Destination (Join-Path $out $checkerName)
    $files += $checkerName
}
$hashLines = foreach ($name in $files | Sort-Object) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $out $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
}
[System.IO.File]::WriteAllText(
    (Join-Path $out 'SHA256SUMS'),
    (($hashLines -join "`n") + "`n"),
    [System.Text.UTF8Encoding]::new($false)
)
Write-Host 'Staged native executables, public runtime and automation guides, resource evidence, and SHA256SUMS.'
