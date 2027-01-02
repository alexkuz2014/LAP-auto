//! Owned Windows emulator launch (single and strict registry). Own an actual Windows Job Object from before
//! the suspended launcher is resumed. Membership is checked against that exact
//! retained job, not any job, not a process scan, not a guessed wrapper PID.
use super::{err, strict_env_name, ControlError};
use super::launch_diagnostic::Capture;
use std::sync::Arc;
use std::os::windows::io::FromRawHandle;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};
use winapi::shared::winerror::WAIT_TIMEOUT;
use winapi::um::fileapi::{CreateFileW, OPEN_EXISTING};
use winapi::um::handleapi::{CloseHandle, INVALID_HANDLE_VALUE, SetHandleInformation};
use winapi::um::jobapi::IsProcessInJob;
use winapi::um::jobapi2::{AssignProcessToJobObject, CreateJobObjectW, QueryInformationJobObject, SetInformationJobObject, TerminateJobObject};
use winapi::um::minwinbase::SECURITY_ATTRIBUTES;
use winapi::um::namedpipeapi::CreatePipe;
use winapi::um::processthreadsapi::{CreateProcessW, GetExitCodeProcess, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, OpenProcess, ResumeThread, TerminateProcess, UpdateProcThreadAttribute, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION};
use winapi::um::synchapi::WaitForSingleObject;
use winapi::um::winbase::{CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, STARTF_USESTDHANDLES, STARTUPINFOEXW, WAIT_OBJECT_0, HANDLE_FLAG_INHERIT};
use winapi::um::winnt::{HANDLE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, GENERIC_READ, GENERIC_WRITE, PROCESS_QUERY_LIMITED_INFORMATION, SYNCHRONIZE};

// WinSDK ProcThreadAttributeValue(ProcThreadAttributeHandleList=2,
// FALSE, TRUE, FALSE); winapi 0.3 omits the macro constant.
const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;

struct OwnedHandle(HANDLE);
// SAFETY: this is an owned, non-pseudohandle Windows kernel handle. Moving
// its sole owner between threads is supported by Win32; only the owner closes.
unsafe impl Send for OwnedHandle {}
impl OwnedHandle {
    fn new(raw: HANDLE, message: &'static str) -> Result<Self, ControlError> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE { Err(err(message)) } else { Ok(Self(raw)) }
    }
}
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: non-null, valid handle owned exactly once by this wrapper.
        unsafe { CloseHandle(self.0); }
    }
}

fn wide(value: &OsStr) -> Result<Vec<u16>, ControlError> {
    let mut result: Vec<u16> = value.encode_wide().collect();
    if result.contains(&0) { return Err(err("Invalid Windows emulator argument or path.")); }
    result.push(0);
    Ok(result)
}
fn quote_windows_arg(value: &OsStr) -> Result<Vec<u16>, ControlError> {
    // Independently quote each argument using Microsoft CRT argv rules.
    let mut out = vec![b'"' as u16];
    let mut slashes = 0usize;
    for ch in value.encode_wide() {
        if ch == 0 { return Err(err("Invalid Windows emulator argument.")); }
        if ch == b'\\' as u16 { slashes += 1; continue; }
        let count = if ch == b'"' as u16 { slashes.saturating_mul(2).saturating_add(1) } else { slashes };
        out.extend(std::iter::repeat_n(b'\\' as u16, count));
        slashes = 0;
        out.push(ch);
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes.saturating_mul(2)));
    out.push(b'"' as u16);
    Ok(out)
}
// Android's Windows launcher locates its own graphics libraries using the native module filename.
// On real SDK 37.3.10, passing a local verbatim \\?\ drive path as lpApplicationName made its
// renderer fail before boot. Keep argv[0], the working directory and Job identity unchanged.
// Never choose another executable, strip UNC, introduce a PATH search or mutate host settings.
fn official_application_spelling(executable: &Path) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Component, Prefix};
    let original=|| executable.as_os_str().to_owned();
    if !matches!(executable.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::VerbatimDisk(_)))
        || !executable.file_name().is_some_and(|s|s.eq_ignore_ascii_case("emulator.exe"))
        || !executable.parent().and_then(Path::file_name).is_some_and(|s|s.eq_ignore_ascii_case("emulator"))
    {return original();}
    let units:Vec<_>=executable.as_os_str().encode_wide().collect();
    let prefix:Vec<_>=OsStr::new(r"\\?\").encode_wide().collect();
    if !units.starts_with(&prefix) || units.len()>=248 {return original();}
    let plain=OsString::from_wide(&units[prefix.len()..]);
    if std::fs::canonicalize(Path::new(&plain)).ok().as_deref()==Some(executable){plain}else{original()}
}
fn command_line(command: &Command) -> Result<Vec<u16>, ControlError> {
    let mut line = quote_windows_arg(command.get_program())?;
    for arg in command.get_args() {
        line.push(b' ' as u16);
        line.extend(quote_windows_arg(arg)?);
        if line.len() >= 32767 { return Err(err("Windows emulator command is too long.")); }
    }
    line.push(0);
    Ok(line)
}
fn environment_block(command: &Command, require_explicit_root: bool) -> Result<Vec<u16>, ControlError> {
    let mut values = BTreeMap::<String, OsString>::new();
    // The strict launcher constructs an explicit env_clear allowlist. Reject
    // any unexpected key rather than inherit arbitrary ambient credentials.
    for (key,value) in command.get_envs() {
        let Some(value) = value else { continue };
        let key = key.to_str().filter(|key| key.is_ascii() && !key.contains('=') && !key.is_empty() && strict_env_name(OsStr::new(key)))
            .ok_or_else(|| err("Unexpected Windows emulator environment variable."))?;
        if values.insert(key.to_ascii_uppercase(), value.to_owned()).is_some() { return Err(err("Ambiguous Windows emulator environment.")); }
    }
    if (require_explicit_root && !values.contains_key("ANDROID_AVD_HOME")) || !values.contains_key("ANDROID_EMULATOR_DISCOVERY_DIR") {
        return Err(err("Strict Windows launch requires explicit AVD and discovery paths."));
    }
    let mut block = Vec::new();
    for (key, value) in values {
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(wide(&value)?);
    }
    block.push(0);
    Ok(block)
}

struct HandleAttributes {
    _storage: Vec<usize>,
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
}
impl HandleAttributes {
    fn handle_list(handles: &mut [HANDLE]) -> Result<Self, ControlError> {
        let mut size = 0usize;
        // SAFETY: documented first size-query call; null pointer and size out.
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size); }
        if size == 0 || size > 1_048_576 { return Err(err("Could not size the private Windows handle list.")); }
        let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let list = storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: stable pointer-aligned storage covers the queried byte count;
        // retained for the attribute-list lifetime.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(err("Could not initialize the private Windows handle list."));
        }
        let result = Self { _storage: storage, list };
        // SAFETY: handles points to the exact inheritable stdio handle array,
        // retained by the caller through CreateProcessW; no other handles listed.
        if unsafe { UpdateProcThreadAttribute(result.list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handles.as_mut_ptr() as _, std::mem::size_of_val(handles), ptr::null_mut(), ptr::null_mut()) } == 0 {
            return Err(err("Could not restrict Windows emulator handle inheritance."));
        }
        Ok(result)
    }
}
impl Drop for HandleAttributes {
    fn drop(&mut self) { unsafe { DeleteProcThreadAttributeList(self.list); } }
}

// Only the retained Job handle is shared with bounded RPC witnesses. Kernel
// queries may run concurrently; Arc keeps the handle valid until all queries
// finish, and OwnedHandle closes it exactly once.
struct JobHandle(OwnedHandle);
unsafe impl Sync for JobHandle {}

#[derive(Clone)]
pub(super) struct JobWitness(Arc<JobHandle>);
impl PartialEq for JobWitness {
    fn eq(&self,other:&Self)->bool { Arc::ptr_eq(&self.0,&other.0) }
}
impl Eq for JobWitness {}
impl JobWitness {
    pub(super) fn contains_live_pid(&self,pid:u32)->Result<bool,ControlError> {
        if pid==0 {return Ok(false);}
        let process=OwnedHandle::new(unsafe {OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,0,pid)},"Could not open the advertised owned worker for membership verification.")?;
        let mut member=0;
        if unsafe {IsProcessInJob(process.0,self.0.0.0,&mut member)}==0 {
            return Err(err("Could not verify the advertised worker's owned job membership."));
        }
        match unsafe {WaitForSingleObject(process.0,0)} {
            WAIT_TIMEOUT=>Ok(member!=0),
            WAIT_OBJECT_0=>Ok(false),
            _=>Err(err("Could not verify owned worker liveness.")),
        }
    }
}

pub(super) struct WindowsOwnedChild {
    job: Arc<JobHandle>,
    launcher: OwnedHandle,
    pub(super) capture: Arc<Capture>,
}
impl WindowsOwnedChild {
    pub(super) fn spawn(command: &Command, require_explicit_root:bool) -> Result<Self, ControlError> {
        let executable = Path::new(command.get_program());
        if !executable.is_absolute() { return Err(err("Strict Windows launch requires an absolute SDK executable.")); }
        let application = wide(&official_application_spelling(executable))?;
        let mut line = command_line(command)?;
        let mut environment = environment_block(command,require_explicit_root)?;
        let current = wide(command.get_current_dir().ok_or_else(|| err("Strict Windows launch requires an explicit working directory."))?.as_os_str())?;
        // SAFETY: CreateJobObjectW returns a non-inherited, unnamed kernel handle.
        let job = OwnedHandle::new(unsafe { CreateJobObjectW(ptr::null_mut(), ptr::null()) }, "Could not create an owned Windows emulator job.")?;
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // No BREAKAWAY_OK / SILENT_BREAKAWAY_OK: descendants stay in this job.
        if unsafe { SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &mut limits as *mut _ as _, std::mem::size_of_val(&limits) as u32) } == 0 {
            return Err(err("Could not configure owned Windows emulator job limits."));
        }
        let mut security: SECURITY_ATTRIBUTES = unsafe { std::mem::zeroed() };
        security.nLength = std::mem::size_of_val(&security) as u32;
        security.bInheritHandle = 1;
        let nul_name = wide(OsStr::new("NUL"))?;
        // SAFETY: only NUL is opened, read/write shared, in an inheritable handle.
        let nul = OwnedHandle::new(unsafe { CreateFileW(nul_name.as_ptr(), GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE, &mut security, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, ptr::null_mut()) }, "Could not open private emulator stdio.")?;
        // Merge stdout and stderr into a single bounded in-memory classifier.
        // Child inherits only the write half and NUL stdin. The parent's read
        // handle cannot leak to descendants and block EOF detection.
        let mut read_handle=ptr::null_mut();let mut write_handle=ptr::null_mut();
        if unsafe{CreatePipe(&mut read_handle,&mut write_handle,&mut security,0)}==0{return Err(err("Could not create private emulator output pipe."));}
        let read=OwnedHandle(read_handle);let write=OwnedHandle(write_handle);
        if unsafe{SetHandleInformation(read.0,HANDLE_FLAG_INHERIT,0)}==0{return Err(err("Could not protect private emulator output reader."));}
        let read=std::mem::ManuallyDrop::new(read);
        let file=unsafe{std::fs::File::from_raw_handle(read.0 as _)};
        let capture=Capture::start(file).map_err(|_|err("Could not start emulator output filter."))?;
        let mut handles = [nul.0,write.0];
        let attributes = HandleAttributes::handle_list(&mut handles)?;
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of_val(&startup) as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = nul.0;
        startup.StartupInfo.hStdOutput = write.0;
        startup.StartupInfo.hStdError = write.0;
        startup.lpAttributeList = attributes.list;
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: executable path explicit, writable command line, double-NUL
        // private Unicode environment, explicit cwd, extended startup and only
        // NUL plus output pipe handle inherited. CREATE_SUSPENDED prevents worker spawn before job attach.
        if unsafe { CreateProcessW(application.as_ptr(), line.as_mut_ptr(), ptr::null_mut(), ptr::null_mut(), 1,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            environment.as_mut_ptr() as _, current.as_ptr(), &mut startup.StartupInfo, &mut process) } == 0 {
            return Err(err("Could not launch the configured Windows SDK emulator."));
        }
        // The successful Win32 call returns both owned handles; close each once.
        let child = OwnedHandle(process.hProcess);
        let primary = OwnedHandle(process.hThread);
        if unsafe { AssignProcessToJobObject(job.0, child.0) } == 0 {
            // No suspended unowned child may execute. Terminate only the exact
            // process handle just returned by CreateProcessW; no PID lookup.
            let _ = unsafe { TerminateProcess(child.0, 1) };
            let _ = unsafe { WaitForSingleObject(child.0, 5000) };
            return Err(err("Could not assign the suspended emulator to its owned job."));
        }
        // The job now owns launcher and all non-breakaway descendants. If resume
        // fails, dropping the retained job also terminates this launch only.
        if unsafe { ResumeThread(primary.0) } == u32::MAX {
            let _ = unsafe { TerminateJobObject(job.0, 1) };
            return Err(err("Could not resume the owned emulator launcher."));
        }
        drop(primary);
        drop(write);
        Ok(Self { job: Arc::new(JobHandle(job)), launcher: child, capture })
    }
    pub(super) fn launcher_exit_code(&self)->Option<i32>{
        if unsafe{WaitForSingleObject(self.launcher.0,0)}!=WAIT_OBJECT_0{return None;}
        let mut code=0;
        if unsafe{GetExitCodeProcess(self.launcher.0,&mut code)}==0{None}else{Some(code as i32)}
    }
    /// Job accounting, not just wrapper exit: QEMU may be a separate worker.
    pub(super) fn is_exited(&self) -> Result<bool, ControlError> {
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: retained exact owned job and accurately sized output buffer.
        if unsafe { QueryInformationJobObject(self.job.0.0, JobObjectBasicAccountingInformation,
            &mut info as *mut _ as _, std::mem::size_of_val(&info) as u32, ptr::null_mut()) } == 0 {
            return Err(err("Could not verify owned Windows emulator job state."));
        }
        Ok(info.ActiveProcesses == 0)
    }
    /// Open only the advertised PID read-only; verify membership of the exact
    /// retained private job while the process handle is live (not merely any job).
    pub(super) fn contains_live_pid(&self, pid: u32) -> Result<bool, ControlError> {
        if self.is_exited()? {return Ok(false);}
        self.witness().contains_live_pid(pid)
    }
    pub(super) fn witness(&self)->JobWitness {JobWitness(self.job.clone())}
    /// QA-only bounded process-identity categories from our actual retained Job.
    /// No PIDs, arguments, or paths are logged. Never enumerate global processes.
    pub(super) fn qa_categories(&self)->Result<Vec<&'static str>, ControlError>{
        use winapi::um::winbase::QueryFullProcessImageNameW;
        use winapi::um::winnt::{JOBOBJECT_BASIC_PROCESS_ID_LIST,JobObjectBasicProcessIdList};
        const MAX: usize=128;
        #[repr(C)] struct List { total:u32, count:u32, ids:[usize;MAX] }
        let mut list=List{total:0,count:0,ids:[0;MAX]};
        if unsafe{QueryInformationJobObject(self.job.0.0,JobObjectBasicProcessIdList,(&mut list as *mut List).cast(),std::mem::size_of::<List>() as u32,ptr::null_mut())}==0 || list.total!=list.count || list.count as usize>MAX {return Err(err("Could not inspect bounded owned job members."));}
        let _=std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        let mut labels=Vec::new();
        for &id in &list.ids[..list.count as usize] {
            let Ok(pid)=u32::try_from(id) else {labels.push("unknown");continue;};
            let Ok(process)=OwnedHandle::new(unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,0,pid)},"Owned member no longer available") else{labels.push("exited");continue;};
            let mut member=0;
            if unsafe{IsProcessInJob(process.0,self.job.0.0,&mut member)}==0 || member==0 || unsafe{WaitForSingleObject(process.0,0)}!=WAIT_TIMEOUT {labels.push("exited");continue;}
            let mut path=[0u16;32768];let mut len=path.len() as u32;
            if unsafe{QueryFullProcessImageNameW(process.0,0,path.as_mut_ptr(),&mut len)}==0 || len as usize>path.len(){labels.push("unknown");continue;}
            use std::os::windows::ffi::OsStringExt;
            let path=std::path::PathBuf::from(OsString::from_wide(&path[..len as usize]));
            let name=path.file_name().and_then(OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
            labels.push(match name.as_str(){"adb.exe"=>"sdk_adb", "emulator.exe"=>"sdk_launcher", "qemu-system-x86_64.exe"|"qemu-system-x86_64-headless.exe"=>"sdk_qemu", "netsimd.exe"|"netsim.exe"=>"sdk_netsim", "crashpad_handler.exe"|"emulator-crash-service.exe"=>"sdk_crash", "cmd.exe"=>"cmd", "powershell.exe"|"pwsh.exe"=>"powershell", "conhost.exe"=>"conhost", _=>"other"});
        }
        labels.sort_unstable();Ok(labels)
    }
    pub(super) fn terminate_and_wait(&self, timeout: Duration) -> Result<(), ControlError> {
        if self.is_exited()? { return Ok(()); }
        if unsafe { TerminateJobObject(self.job.0.0, 1) } == 0 && !self.is_exited()? {
            return Err(err("Could not terminate the owned Windows emulator job."));
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.is_exited()? { return Ok(()); }
            thread::sleep(Duration::from_millis(100));
        }
        if self.is_exited()? { Ok(()) } else { Err(err("Owned Windows emulator job exit is unconfirmed.")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Pure test-binary helpers (never an SDK/game process). Only the owning
    // Windows test creates a private marker and starts these ignored tests.
    fn fixture_dir() -> Option<std::path::PathBuf> {
        let root = std::path::PathBuf::from(std::env::var_os("ANDROID_EMULATOR_DISCOVERY_DIR")?);
        root.join("lap-job-fixture.marker").is_file().then_some(root)
    }
    fn fixture_command(root: &Path, test: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", test]).current_dir(root).env_clear()
            .env("ANDROID_AVD_HOME", root).env("ANDROID_EMULATOR_DISCOVERY_DIR", root)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        for name in ["SystemRoot", "WINDIR", "TEMP", "TMP", "PATH"] {
            if let Some(value) = std::env::var_os(name) { command.env(name, value); }
        }
        command
    }
    #[test]
    #[ignore]
    fn native_job_worker_fixture() {
        if fixture_dir().is_some() { thread::sleep(Duration::from_secs(10)); }
    }
    #[test]
    #[ignore]
    fn native_job_launcher_fixture() {
        let Some(root) = fixture_dir() else { return; };
        let mut worker = fixture_command(&root, "windows_owned::tests::native_job_worker_fixture").spawn().unwrap();
        std::fs::write(root.join("worker.pid"), worker.id().to_string()).unwrap();
        let _ = worker.wait();
    }
    #[test]
    #[ignore]
    fn native_job_wrapper_exit_fixture() {
        let Some(root)=fixture_dir() else{return};
        let worker=fixture_command(&root,"windows_owned::tests::native_job_worker_fixture").spawn().unwrap();
        std::fs::write(root.join("worker.pid"),worker.id().to_string()).unwrap();
        // Simulates the Windows SDK launcher which leaves a GUI/QEMU worker
        // in the same job. Dropping std Child does not kill its process.
        std::process::exit(0);
    }
    #[test]
    fn native_job_remains_live_after_wrapper_exit_in_single_mode() {
        let fixture=tempfile::tempdir().unwrap();let root=std::fs::canonicalize(fixture.path()).unwrap();
        std::fs::write(root.join("lap-job-fixture.marker"),b"test only").unwrap();
        let command=fixture_command(&root,"windows_owned::tests::native_job_wrapper_exit_fixture");
        let child=WindowsOwnedChild::spawn(&command,false).unwrap();
        let deadline=Instant::now()+Duration::from_secs(5);
        while child.launcher_exit_code().is_none(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(50));}
        let pid: u32=std::fs::read_to_string(root.join("worker.pid")).unwrap().parse().unwrap();
        assert_eq!(child.launcher_exit_code(),Some(0));assert!(!child.is_exited().unwrap());assert!(child.contains_live_pid(pid).unwrap());
        child.terminate_and_wait(Duration::from_secs(5)).unwrap();assert!(child.is_exited().unwrap());
    }
    #[test]
    #[ignore]
    fn native_job_early_exit_fixture(){
        if fixture_dir().is_none(){return;}
        use std::io::Write;
        println!("\nERROR | Not enough disk space to run AVD PRIVATE_NAME");
        eprintln!("PRIVATE-TOKEN fixture stderr");
        std::io::stdout().flush().unwrap();std::io::stderr().flush().unwrap();std::process::exit(29);
    }
    #[test]
    fn native_job_captures_safe_reason_from_early_exit_without_raw_text(){
        use super::super::launch_diagnostic::{Stage,StartupDiagnostic};
        let fixture=tempfile::tempdir().unwrap();let root=std::fs::canonicalize(fixture.path()).unwrap();
        std::fs::write(root.join("lap-job-fixture.marker"),b"test only").unwrap();
        let mut command=fixture_command(&root,"windows_owned::tests::native_job_early_exit_fixture");command.arg("--nocapture");
        let child=WindowsOwnedChild::spawn(&command,false).unwrap();let deadline=Instant::now()+Duration::from_secs(5);
        while !child.is_exited().unwrap(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(50));}
        child.capture.wait_for_drain();
        let diag=StartupDiagnostic::new(Stage::ProcessExit,child.launcher_exit_code(),Some(&child.capture));
        assert_eq!(diag.code(),"emu_disk_space");assert_eq!(diag.exit_code(),Some(29));
        assert!(!format!("{diag:?} {}",diag.message()).contains("PRIVATE"));
    }
    #[test]
    fn native_job_contains_worker_and_excludes_unrelated_process() {
        let fixture = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(fixture.path()).unwrap();
        std::fs::write(root.join("lap-job-fixture.marker"), b"test only").unwrap();
        let command = fixture_command(&root, "windows_owned::tests::native_job_launcher_fixture");
        let child = WindowsOwnedChild::spawn(&command,true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        let pid = loop {
            if let Ok(text) = std::fs::read_to_string(root.join("worker.pid")) {
                if let Ok(pid) = text.parse::<u32>() { if pid != 0 { break pid; } }
            }
            assert!(Instant::now() < deadline, "owned fixture worker did not report its PID");
            thread::sleep(Duration::from_millis(50));
        };
        assert!(child.contains_live_pid(pid).unwrap());
        assert!(!child.contains_live_pid(std::process::id()).unwrap());
        child.terminate_and_wait(Duration::from_secs(5)).unwrap();
        assert!(child.is_exited().unwrap());
        assert!(!child.contains_live_pid(pid).unwrap());
    }
    #[test]
    fn quoted_arguments_and_explicit_environment_are_data_only() {
        assert_eq!(String::from_utf16(&quote_windows_arg(OsStr::new("C:\\Program Files\\sdk\\")).unwrap()).unwrap(), "\"C:\\Program Files\\sdk\\\\\"");
        assert_eq!(String::from_utf16(&quote_windows_arg(OsStr::new("a\"b")).unwrap()).unwrap(), "\"a\\\"b\"");
        let mut command = Command::new("unused.exe");
        command.env_clear().env("ANDROID_AVD_HOME", "fixture-avd").env("ANDROID_EMULATOR_DISCOVERY_DIR", "fixture-discovery").env("SystemRoot", "fixture-root");
        let block = String::from_utf16(&environment_block(&command,true).unwrap()).unwrap();
        assert!(block.ends_with("\0\0"));
        assert!(block.contains("ANDROID_AVD_HOME=fixture-avd\0"));
        command.env("BOT_TOKEN", "FAKE_SECRET");
        let error = environment_block(&command,true).unwrap_err();
        assert!(!error.to_string().contains("FAKE_SECRET"));
    }
}

#[cfg(test)]
mod sdk_module_spelling_tests {
    use super::*;
    #[test]
    fn only_a_proved_same_short_local_sdk_executable_gains_normal_drive_spelling() {
        let temp=tempfile::tempdir().unwrap();
        let package=temp.path().join("emulator");
        std::fs::create_dir(&package).unwrap();
        let exe=package.join("emulator.exe");
        std::fs::write(&exe,b"not executed").unwrap();
        let canonical=std::fs::canonicalize(&exe).unwrap();
        let result=official_application_spelling(&canonical);
        assert!(Path::new(&result).is_absolute());
        assert_eq!(std::fs::canonicalize(&result).unwrap(),canonical);
        assert!(!result.to_string_lossy().starts_with(r"\\?\"));
        let missing=canonical.with_extension("missing.exe");
        assert_eq!(official_application_spelling(&missing), missing.as_os_str());
        let unc=Path::new(r"\\?\UNC\test.invalid\share\emulator\emulator.exe");
        assert_eq!(official_application_spelling(unc), unc.as_os_str());
    }
}
