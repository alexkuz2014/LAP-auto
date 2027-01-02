# Windows CI-only. No password, accounts, ADB, runtime capture or product logging.
$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_OS -cne 'Windows' -or $env:LAP_DISPOSABLE_BOOT_CI -cne '1' -or $env:LAP_QA_KEYBOARD -cne 'persist-test') {throw 'Disposable CI gate missing'}
$temp=[IO.Path]::GetFullPath($env:RUNNER_TEMP).TrimEnd('\')+'\'
$avd=[IO.Path]::GetFullPath($env:ANDROID_AVD_HOME).TrimEnd('\')+'\'
if (!$avd.StartsWith($temp,[StringComparison]::OrdinalIgnoreCase)) {throw 'Foreign device root'}
$config=[IO.File]::ReadAllText((Join-Path $avd 'LAP_Auto.avd/config.ini'))
if ($config -notmatch '(?im)^image\.sysdir\.1[ \t]*=[ \t]*system-images[/\\]+android-34[/\\]+default[/\\]+x86_64[/\\]*\s*$') {throw 'Only pristine AOSP 34 guest is eligible; no Play login UI'}
$root=[IO.Path]::GetFullPath((Join-Path $env:ANDROID_HOME 'emulator')).TrimEnd('\')+'\'
if ($env:LAP_SMOKE_TEST_PID -notmatch '^[1-9][0-9]+$') {throw 'Missing test owner'}
if (!(Test-Path -LiteralPath $env:LAP_TEST_OCR -PathType Leaf)) {throw 'Verified OCR unavailable'}
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing.dll -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Threading;
public class LabHostInput {
 [StructLayout(LayoutKind.Sequential)] public struct Rect {public int l,t,r,b;}
 [StructLayout(LayoutKind.Sequential)] struct Pt {public int x,y;}
 [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
 [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h,out Rect r);
 [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h,ref Pt p);
 [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint id);
 [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll",SetLastError=true)] static extern bool PostMessage(IntPtr h,uint msg,IntPtr wp,IntPtr lp);
 public static void CloseNormally(IntPtr h,int id){Focus(h,id);if(!PostMessage(h,0x10,IntPtr.Zero,IntPtr.Zero))throw new Exception("Native close request failed");}
 public static void ClickBack(IntPtr h,int id){Move(h,id,0.07,0.058);mouse_event(2,0,0,0,UIntPtr.Zero);Thread.Sleep(60);mouse_event(4,0,0,0,UIntPtr.Zero);}
 [DllImport("user32.dll")] static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Pt p);
 [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h,uint what);
 [DllImport("user32.dll")] static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr info);
 [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code,uint kind);
 [StructLayout(LayoutKind.Sequential)] struct Keyboard {public ushort vk,scan;public uint flags,time;public UIntPtr extra;}
 [StructLayout(LayoutKind.Sequential)] struct Mouse {public int x,y;public uint data,flags,time;public UIntPtr extra;}
 [StructLayout(LayoutKind.Explicit)] struct U { [FieldOffset(0)]public Keyboard keys; [FieldOffset(0)]public Mouse mouse; }
 [StructLayout(LayoutKind.Sequential)] struct Input {public uint type;public U u;}
 [DllImport("user32.dll",SetLastError=true)] static extern uint SendInput(uint count, Input[] input, int size);
 static void Key(ushort scan, bool up) {
   var e=new Input{type=1,u=new U{keys=new Keyboard{scan=scan,flags=(uint)(up?10:8)}}};
   if(SendInput(1,new Input[]{e},Marshal.SizeOf(typeof(Input)))!=1)throw new Exception("Test runner rejected native scancode injection");
 }
 [DllImport("user32.dll")] static extern bool EnumWindows(EnumCb cb,IntPtr user); delegate bool EnumCb(IntPtr h,IntPtr unused);
 public static void Start(){SetProcessDPIAware();}
 public static IntPtr Find(int owner) { IntPtr found=IntPtr.Zero; long best=0;
   EnumWindows(delegate(IntPtr h,IntPtr u){uint id; Rect r;
     if(GetWindowThreadProcessId(h,out id)!=0 && id==owner && IsWindowVisible(h) && GetClientRect(h,out r) && r.r>=150 && r.b>=210 && r.r<r.b*1.6 && (long)r.r*r.b>best){found=h;best=(long)r.r*r.b;}
     return true;},IntPtr.Zero);
   return found;
 }
 public static void Focus(IntPtr h,int id) {uint actual;
   if(GetWindowThreadProcessId(h,out actual)==0||id!=actual||!IsWindowVisible(h))throw new Exception("Test window no longer owned");
   if(GetForegroundWindow()!=h){SetForegroundWindow(h);Thread.Sleep(120);}
   if(GetForegroundWindow()!=h)throw new Exception("Runner has no exclusive foreground for emulator");
 }
 public static void Frame(IntPtr h,int id,string path){Focus(h,id);Rect r;
   if(!GetClientRect(h,out r)||r.r<150||r.b<200||r.r>4000||r.b>4000)throw new Exception("No bounded client frame");
   using(var baseImg=new Bitmap(r.r,r.b,PixelFormat.Format32bppArgb)){
     using(var g=Graphics.FromImage(baseImg)){var dc=g.GetHdc();bool ok;try{ok=PrintWindow(h,dc,3);} finally{g.ReleaseHdc(dc);} if(!ok)throw new Exception("Owned client frame unavailable");}
     using(var outImg=new Bitmap(r.r*2,r.b*2,PixelFormat.Format24bppRgb)){
       using(var g=Graphics.FromImage(outImg)){g.InterpolationMode=InterpolationMode.HighQualityBicubic;g.DrawImage(baseImg,0,0,outImg.Width,outImg.Height);}
       outImg.Save(path,ImageFormat.Png);
     }
   }
 }
 static void Move(IntPtr h,int id,double x,double y){Focus(h,id); Rect r;GetClientRect(h,out r);Pt p=new Pt{x=(int)(r.r*x),y=(int)(r.b*y)};
   if(!ClientToScreen(h,ref p)||GetAncestor(WindowFromPoint(p),2)!=h||!SetCursorPos(p.x,p.y))throw new Exception("Input point not inside owned foreground window");
 }
 public static void Swipe(IntPtr h,int id){Move(h,id,0.5,0.83);mouse_event(2,0,0,0,UIntPtr.Zero);
   try{for(int j=1;j<=16;j++){Move(h,id,0.5,0.83-j*0.037);Thread.Sleep(20);}}finally{mouse_event(4,0,0,0,UIntPtr.Zero);}}
 public static void ClickOcr(IntPtr h,int id,double x,double y){Rect r;GetClientRect(h,out r);
   Move(h,id,x/(2*r.r),y/(2*r.b));mouse_event(2,0,0,0,UIntPtr.Zero);Thread.Sleep(60);mouse_event(4,0,0,0,UIntPtr.Zero);}
 public static void TypeMarker(IntPtr h,int id){foreach(char c in "SETTINGS"){Focus(h,id);byte scan=(byte)MapVirtualKey((uint)c,0);
   if(scan==0)throw new Exception("Host scan code unavailable");Key(scan,false);Thread.Sleep(35);Key(scan,true);Thread.Sleep(45);}}
}
'@
[LabHostInput]::Start()
$watch=[Diagnostics.Stopwatch]::StartNew()
$h=[IntPtr]::Zero;$owner=0
while ($watch.Elapsed.TotalSeconds -lt 100 -and $h -eq [IntPtr]::Zero) {
 $procs=@(Get-CimInstance Win32_Process)
 $ids=@([int]$env:LAP_SMOKE_TEST_PID)
 for ($i=0;$i -lt 7;$i++) {$ids+=@($procs|Where-Object {$ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId}|ForEach-Object ProcessId)}
 foreach($pr in $procs){
   if($ids -notcontains $pr.ProcessId -or !$pr.ExecutablePath -or $pr.Name -notin @('emulator.exe','qemu-system-x86_64.exe')){continue}
   if(![IO.Path]::GetFullPath($pr.ExecutablePath).StartsWith($root,[StringComparison]::OrdinalIgnoreCase)){continue}
   $h=[LabHostInput]::Find($pr.ProcessId)
   if ($h -ne [IntPtr]::Zero){$owner=[int]$pr.ProcessId;break}
 }
 if($h -eq [IntPtr]::Zero){Start-Sleep -Milliseconds 500}
}
if($h -eq [IntPtr]::Zero){throw 'No visible, attributable Android window'}
Write-Host 'Owned native Android window verified. Guest input not yet verified.'
$scratch=Join-Path $env:RUNNER_TEMP ('visible-field-'+[guid]::NewGuid().ToString('N')+'.png')
function Words(){
 [LabHostInput]::Frame($h,$owner,$scratch)
 # Windows PowerShell 5 treats even benign redirected native stderr as a
 # terminating error with ErrorActionPreference=Stop. Drain it privately.
 $si=New-Object Diagnostics.ProcessStartInfo
 $si.FileName=$env:LAP_TEST_OCR
 $data=Join-Path (Split-Path -Parent $env:LAP_TEST_OCR) 'tessdata'
 $si.Arguments=('"'+$scratch+'" stdout --tessdata-dir "'+$data+'" -l eng --psm 11 -c tessedit_create_tsv=1')
 $si.UseShellExecute=$false;$si.RedirectStandardOutput=$true;$si.RedirectStandardError=$true;$si.CreateNoWindow=$true
 $native=[Diagnostics.Process]::Start($si)
 try {
   $output=$native.StandardOutput.ReadToEndAsync()
   $discard=$native.StandardError.ReadToEndAsync()
   if(!$native.WaitForExit(20000)){try{$native.Kill()}catch{}; throw 'Readback OCR timed out'}
   $rows=$output.GetAwaiter().GetResult() -split [Environment]::NewLine
   $null=$discard.GetAwaiter().GetResult()
   if ($native.ExitCode -ne 0) {throw 'Readback OCR returned nonzero'}
 } finally {$native.Dispose()}
 $objs=@($rows | ConvertFrom-Csv -Delimiter ([char]9) | Where-Object { $_.level -eq '5' -and [double]$_.conf -ge 35 })
 return $objs
}

function ClickWord($word){
 [LabHostInput]::ClickOcr($h,$owner,([double]$word.left+0.5*[double]$word.width),([double]$word.top+0.5*[double]$word.height))
}
function Target($items,[string]$one,[string]$two=''){
 for($k=0;$k -lt $items.Count;$k++){
   if($items[$k].text -imatch $one){
     if(!$two -or ($k+1 -lt $items.Count -and $items[$k+1].text -imatch $two -and [Math]::Abs(([int]$items[$k+1].top)-([int]$items[$k].top)) -lt 25)){return $items[$k]}
   }
 }
}
function FindTarget([string]$one,[string]$two='', [bool]$scroll=$false, [string]$context=''){
 for($j=0; $j -lt 24; $j++){
   $w=@(Words);$all=($w.text -join ' ')
   if($all -match '(?i)sign in|password|verify your account|enter email') {throw 'Unexpected account UI; no input'}
   if(!$context -or $all -match $context){
      $item=Target $w $one $two;if($item){return $item}
   }
   if($scroll -and $j%4 -eq 3){[LabHostInput]::Swipe($h,$owner)}
   Start-Sleep -Seconds 1
 }
 throw ('Expected safe UI target not located: '+$one)
}
try {
 # The app drawer is verified before typing. This is a fixed search for local
 # system Settings, never account credentials or text taken from the screen.
 $field=$null
 for($j=0; $j -lt 78 -and !$field; $j++){
    $w=@(Words);$all=($w.text -join ' ')
    if($all -match '(?i)sign in|password|verify your account|enter email'){throw 'Unexpected account UI'}
    $field=Target $w '^search$' '^(apps|your|for)$'
    if(!$field){
       if($j -ge 7 -and $j%4 -eq 3){[LabHostInput]::Swipe($h,$owner)}
       Start-Sleep -Seconds 3
    }
 }
 if(!$field){throw 'No credential-free app drawer search field'}
 $setting=Target $w '^settings$'
 if(!$setting){
   ClickWord $field;Start-Sleep -Milliseconds 750;[LabHostInput]::TypeMarker($h,$owner)
   for($k=0;$k -lt 20 -and !$setting;$k++){
     $w=@(Words)
     $results=@($w|Where-Object {$_.text -imatch '^settings$' -and [int]$_.top -gt [int]$field.top+30})
     if($results.Count){$setting=$results[0];break}
     Start-Sleep -Seconds 1
   }
   if(!$setting){throw 'No separate local Settings launcher result after scan-code search'}
   Write-Host 'Native physical scan codes reached harmless AOSP Settings search.'
 }
 ClickWord $setting;Start-Sleep -Seconds 2
 $display=FindTarget '^display$' '' $true '(?i)settings|battery|storage|notifications|sound|network|apps'
 ClickWord $display;Start-Sleep -Seconds 1
 $timeout=FindTarget '^screen $timeout;Start-Sleep -Seconds 1
 $long=FindTarget '^10$' '^minutes$' $true '(?i)screen timeout'
 ClickWord $long;Start-Sleep -Seconds 2
 # Android's top navigation button leads to Display. Verify that same screen
 # and its currently chosen timeout summary, rather than a list of options.
 $w=@(Words);$all=($w.text -join ' ')
 if($all -match '(?i)screen timeout' -and $all -match '(?i)(15|30)\s+seconds') {
   [LabHostInput]::ClickBack($h,$owner);Start-Sleep -Seconds 1
 }
 $display=FindTarget '^screen$' '^timeout$' $true '(?i)display|brightness|theme|colors|font'
 $w=@(Words);$all=($w.text -join ' ')
 if($all -notmatch '(?i)10\s+minutes' -or $all -match '(?i)(15|30)\s+seconds'){throw '10-minute Display summary not confirmed'}
 Write-Host 'VERIFIED visible Android settings now summarize a 10-minute screen timeout.'
 # Normal native editor/window shutdown only; no termination or account action.
 [LabHostInput]::CloseNormally($h,$owner)
} finally {if(Test-Path -LiteralPath $scratch){[IO.File]::Delete($scratch)}}
 '^timeout $timeout;Start-Sleep -Seconds 1
 $long=FindTarget '^10$' '^minutes$' $true '(?i)screen timeout'
 ClickWord $long;Start-Sleep -Seconds 2
 # Android's top navigation button leads to Display. Verify that same screen
 # and its currently chosen timeout summary, rather than a list of options.
 $w=@(Words);$all=($w.text -join ' ')
 if($all -match '(?i)screen timeout' -and $all -match '(?i)(15|30)\s+seconds') {
   [LabHostInput]::ClickBack($h,$owner);Start-Sleep -Seconds 1
 }
 $display=FindTarget '^screen$' '^timeout$' $true '(?i)display|brightness|theme|colors|font'
 $w=@(Words);$all=($w.text -join ' ')
 if($all -notmatch '(?i)10\s+minutes' -or $all -match '(?i)(15|30)\s+seconds'){throw '10-minute Display summary not confirmed'}
 Write-Host 'VERIFIED visible Android settings now summarize a 10-minute screen timeout.'
 # Normal native editor/window shutdown only; no termination or account action.
 [LabHostInput]::CloseNormally($h,$owner)
} finally {if(Test-Path -LiteralPath $scratch){[IO.File]::Delete($scratch)}}
 $true '(?i)display|brightness|theme|colors|font'
 $w=@(Words);$all=($w.text -join ' ')
 if($all -match '(?i)10\s+minutes'){throw 'Initial screen timeout was already the marker; invalid fixture'}
 ClickWord $timeout;Start-Sleep -Seconds 1
 $long=FindTarget '^10$' '^minutes$' $true '(?i)screen timeout'
 ClickWord $long;Start-Sleep -Seconds 2
 # Android's top navigation button leads to Display. Verify that same screen
 # and its currently chosen timeout summary, rather than a list of options.
 $w=@(Words);$all=($w.text -join ' ')
 if($all -match '(?i)screen timeout' -and $all -match '(?i)(15|30)\s+seconds') {
   [LabHostInput]::ClickBack($h,$owner);Start-Sleep -Seconds 1
 }
 $display=FindTarget '^screen$' '^timeout$' $true '(?i)display|brightness|theme|colors|font'
 $w=@(Words);$all=($w.text -join ' ')
 if($all -notmatch '(?i)10\s+minutes' -or $all -match '(?i)(15|30)\s+seconds'){throw '10-minute Display summary not confirmed'}
 Write-Host 'VERIFIED visible Android settings now summarize a 10-minute screen timeout.'
 # Normal native editor/window shutdown only; no termination or account action.
 [LabHostInput]::CloseNormally($h,$owner)
} finally {if(Test-Path -LiteralPath $scratch){[IO.File]::Delete($scratch)}}
