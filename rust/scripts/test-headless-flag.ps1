# Shared, bounded native package checks; operates only on the supplied executable and scratch profile.
function Test-HeadlessFlag(
    [string]$Flag,
    [Parameter(Mandatory)][string]$ExecutablePath,
    [Parameter(Mandatory)][string]$Sandbox,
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
