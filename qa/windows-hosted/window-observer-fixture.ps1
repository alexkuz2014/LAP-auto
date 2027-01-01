$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows') {throw 'Disposable hosted Windows fixture only'}
$root=Join-Path $env:RUNNER_TEMP ('lap-own-window-'+[Guid]::NewGuid().ToString('N'))
$sdk=Join-Path $root 'emulator'
$foreign=Join-Path $root 'emulator-other'
New-Item -ItemType Directory -Path $root,$sdk,$foreign | Out-Null
$fixture=Join-Path $sdk 'emulator.exe'
$child=Join-Path $sdk 'qemu-system-x86_64.exe'
$outside=Join-Path $foreign 'qemu-system-x86_64.exe'
Add-Type -OutputAssembly $fixture -OutputType WindowsApplication -ReferencedAssemblies 'System.Windows.Forms.dll','System.Drawing.dll' -TypeDefinition @'
using System;
using System.IO;
using System.Threading;
using System.Diagnostics;
using System.Windows.Forms;
using System.Drawing;
public static class OwnWindow {
    public static void AwaitGate(string path) {
        for(int i=0; i<200 && !File.Exists(path); ++i) Thread.Sleep(50);
        if (!File.Exists(path)) Environment.Exit(4);
    }
    static void Ready(string directory) {
        string writing=Path.Combine(directory,"writing");
        File.WriteAllText(writing,Process.GetCurrentProcess().Id.ToString());
        File.Move(writing,Path.Combine(directory,"ready"));
    }
    [STAThread] public static void Main(string[] args) {
        string mode=args[0], control=args[1];
        AwaitGate(Path.Combine(control,"go"));
        if (mode == "wrapper" || mode == "orphan") {
            var p=Process.Start(new ProcessStartInfo(args[2], "\"window\" \""+control+"\"") {UseShellExecute=false});
            if(mode=="wrapper") p.WaitForExit(30000);
            return;
        }
        if(mode=="hidden"){
            Ready(control);
            Thread.Sleep(30000);
            return;
        }
        using(var form=new Form()){
            form.Text="LAP own synthetic observer fixture";
            form.ClientSize=new Size(320,220);
            form.ShowInTaskbar=true;
            form.StartPosition=FormStartPosition.CenterScreen;
            var timer=new System.Windows.Forms.Timer(){Interval=30000};
            timer.Tick+=(o,e)=>form.Close();
            form.Shown+=(o,e)=> {
                Ready(control);
                timer.Start();
            };
            Application.Run(form);
            timer.Dispose();
        }
    }
}
'@
Copy-Item -LiteralPath $fixture -Destination $child
Copy-Item -LiteralPath $fixture -Destination $outside
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public sealed class OwnNative : IDisposable {
    [DllImport("kernel32.dll",SetLastError=true,CharSet=CharSet.Unicode)]
    static extern IntPtr CreateJobObject(IntPtr attr, string name);
    [DllImport("kernel32.dll",SetLastError=true)] public static extern bool AssignProcessToJobObject(IntPtr job,IntPtr process);
    [DllImport("kernel32.dll",SetLastError=true)] static extern bool TerminateJobObject(IntPtr job,uint status);
    [DllImport("kernel32.dll",SetLastError=true)] static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll",SetLastError=true)] static extern IntPtr OpenProcess(uint mask,bool inherit,int pid);
    [DllImport("kernel32.dll",SetLastError=true)] static extern bool IsProcessInJob(IntPtr process,IntPtr job,out bool member);
    [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr handle,uint milliseconds);
    public IntPtr Job=CreateJobObject(IntPtr.Zero,null);
    public bool Contains(int id) {
        if(Job==IntPtr.Zero || id<=0)return false;
        // PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, no mutation.
        IntPtr p=OpenProcess(0x00101000,false,id);
        if(p==IntPtr.Zero)return false;
        try {bool inside;return IsProcessInJob(p,Job,out inside) && inside && WaitForSingleObject(p,0)==258;}
        finally {CloseHandle(p);}
    }
    public void Dispose() {
        if(Job!=IntPtr.Zero){TerminateJobObject(Job,0);CloseHandle(Job);Job=IntPtr.Zero;}
    }
    [StructLayout(LayoutKind.Sequential)] struct RECT {public int left,top,right,bottom;}
    delegate bool Callback(IntPtr window,IntPtr ignored);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback,IntPtr ignored);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window,out int process);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window,out RECT rectangle);
    public static bool HasClient(IntPtr window,int expectedPid) {
        int owner;RECT r;
        if(window==IntPtr.Zero || GetWindowThreadProcessId(window,out owner)==0 || owner!=expectedPid)return false;
        return IsWindowVisible(window) && GetClientRect(window,out r) && r.right-r.left>=100 && r.bottom-r.top>=100;
    }
    public static bool HasTopLevelClient(int expectedPid) {
        bool positive=false;
        EnumWindows((window,ignored)=>{
            if(HasClient(window,expectedPid)){positive=true;return false;}
            return true;
        },IntPtr.Zero);
        return positive;
    }
}
'@
function Test-SdkPath($child) {
    $sdkRoot=[IO.Path]::GetFullPath($sdk)+'\'
    return ($child.ExecutablePath -and $child.Name -in @('emulator.exe','qemu-system-x86_64.exe','qemu-system-x86_64-headless.exe') -and [IO.Path]::GetFullPath($child.ExecutablePath).StartsWith($sdkRoot,[StringComparison]::OrdinalIgnoreCase))
}
function Qualify($name,$mode,$executable) {
    $case=Join-Path $root $name
    New-Item -ItemType Directory -Path $case | Out-Null
    $si=[Diagnostics.ProcessStartInfo]::new()
    $si.FileName=$executable
    $si.Arguments=('"'+$mode+'" "'+$case+'" "'+$child+'"')
    $si.UseShellExecute=$false
    $owned=[OwnNative]::new()
    $p=[Diagnostics.Process]::Start($si)
    try {
        # The fixture cannot spawn its child until assigned to this exact private job.
        if ($owned.Job -eq [IntPtr]::Zero -or ![OwnNative]::AssignProcessToJobObject($owned.Job,$p.Handle)) {throw 'Fixture job attach failed'}
        New-Item -ItemType File -Path (Join-Path $case 'go') | Out-Null
        $ready=Join-Path $case 'ready'
        $end=(Get-Date).AddSeconds(10)
        do {
            if ((Get-Date) -ge $end) {throw 'Native fixture never reported its own ready marker'}
            Start-Sleep -Milliseconds 100
        } until (Test-Path -LiteralPath $ready)
        if ($mode -eq 'orphan' -and !$p.WaitForExit(4000)) {throw 'Fixture wrapper must have exited'}
        $id=[int](Get-Content -LiteralPath $ready)
        $end=(Get-Date).AddSeconds(4)
        do {
            # Same live-snapshot algorithm as ordinary_sdk_probe.rs
            $children=@(Get-CimInstance Win32_Process)
            $ids=@([int]$PID)
            for ($i=0; $i -lt 6; $i++) {
                $ids+=@($children | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId } | ForEach-Object ProcessId)
            }
            $candidate=@($children | Where-Object ProcessId -eq $id)
            if ($candidate.Count -ne 1) {throw 'Fixture process lookup failed'}
            $path=Test-SdkPath $candidate[0]
            $descendant=($ids -contains $id)
            $member=$owned.Contains($id)
            $process=Get-Process -Id $id
            $main=($process.MainWindowHandle -ne [IntPtr]::Zero)
            $mainClient=[OwnNative]::HasClient($process.MainWindowHandle,$id)
            $enumClient=[OwnNative]::HasTopLevelClient($id)
            if ($enumClient -or $mode -eq 'hidden') {break}
            Start-Sleep -Milliseconds 200
        } while ((Get-Date) -lt $end)
        $legacy=($path -and $descendant -and $main)
        $proposed=($path -and $member -and $enumClient)
        $line="CASE ${name}: sdk_path=$path live_snapshot_descendant=$descendant exact_job=$member main_hwnd=$main main_client_100x100=$mainClient enumerated_client_100x100=$enumClient original=$legacy proposed=$proposed"
        Write-Host $line
        $line >> $env:GITHUB_STEP_SUMMARY
        if (!$member) {throw 'Ground-truth fixture job membership unavailable'}
        if ($mode -eq 'hidden') {
            if (!$path -or !$descendant -or $proposed -or $enumClient) {throw 'Hidden negative control failed'}
        } elseif ($name -eq 'foreign') {
            if ($path -or !$descendant -or !$enumClient -or $proposed) {throw 'Sibling-prefix path negative control failed'}
        } elseif ($mode -eq 'orphan') {
            if (!$path -or $descendant -or !$enumClient -or !$proposed -or $legacy) {throw 'Exited-wrapper false-negative was not reproduced'}
        } else {
            if (!$path -or !$descendant -or !$enumClient -or !$proposed) {throw 'Positive native ownership/window control failed'}
        }
    } finally {
        $owned.Dispose()
        $p.Dispose()
    }
}
Qualify 'direct' 'window' $fixture
Qualify 'wrapper-live' 'wrapper' $fixture
Qualify 'wrapper-exited' 'orphan' $fixture
Qualify 'foreign' 'window' $outside
Qualify 'hidden' 'hidden' $fixture
Write-Host 'Qualified synthetic fixture only; no Android window, guest or sign-in has been measured.'
