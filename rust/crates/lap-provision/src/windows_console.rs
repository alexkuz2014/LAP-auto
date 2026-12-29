//! Explicit Windows console creation for the official Java SDK license review.
//! Unlike std::process's inherited stdio defaults, a GUI started from a
//! redirected shell cannot route the license prompts into a hidden pipe.
//! No shell, no accepted-license synthesis, no global stdio/environment changes.
use super::{check_cancel,err,ProvisionError};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::process::Command;
use std::ptr;
use std::sync::atomic::AtomicBool;
use std::time::{Duration,Instant};
use winapi::shared::winerror::WAIT_TIMEOUT;
use winapi::um::handleapi::CloseHandle;
use winapi::um::jobapi2::{AssignProcessToJobObject,CreateJobObjectW,SetInformationJobObject,TerminateJobObject};
use winapi::um::processthreadsapi::{CreateProcessW,GetExitCodeProcess,ResumeThread,TerminateProcess,PROCESS_INFORMATION,STARTUPINFOW};
use winapi::um::synchapi::WaitForSingleObject;
use winapi::um::winbase::{CREATE_NEW_CONSOLE,CREATE_SUSPENDED,CREATE_UNICODE_ENVIRONMENT,WAIT_OBJECT_0};
use winapi::um::winnt::{HANDLE,JOBOBJECT_EXTENDED_LIMIT_INFORMATION,JobObjectExtendedLimitInformation,JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE};

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle { fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseHandle(self.0); } } } }

fn wide(value:&OsStr) -> Result<Vec<u16>,ProvisionError> {
    let mut out:Vec<u16>=value.encode_wide().collect();
    if out.contains(&0) { return Err(err("Invalid Windows SDK review path or argument.")); }
    out.push(0); Ok(out)
}
fn quote_windows_arg(value:&OsStr) -> Result<Vec<u16>,ProvisionError> {
    // Microsoft CRT argv quoting: backslashes immediately before a quote
    // or the closing quote are doubled. Everything is independently quoted.
    let mut out=vec![b'"' as u16];
    let mut slashes=0usize;
    for ch in value.encode_wide() {
        if ch==0 { return Err(err("Invalid Windows SDK review argument.")); }
        if ch==b'\\' as u16 { slashes+=1; continue; }
        if ch==b'"' as u16 { out.extend(std::iter::repeat(b'\\' as u16).take(slashes*2+1)); }
        else { out.extend(std::iter::repeat(b'\\' as u16).take(slashes)); }
        slashes=0; out.push(ch);
    }
    out.extend(std::iter::repeat(b'\\' as u16).take(slashes*2)); out.push(b'"' as u16); Ok(out)
}
fn command_line(command:&Command) -> Result<Vec<u16>,ProvisionError> {
    let mut line=quote_windows_arg(command.get_program())?;
    for arg in command.get_args() { line.push(b' ' as u16); line.extend(quote_windows_arg(arg)?); }
    if line.len()>=32767 { return Err(err("SDK review command is too long.")); }
    line.push(0); Ok(line)
}
fn environment_block(command:&Command) -> Result<Vec<u16>,ProvisionError> {
    // java_command uses env_clear() and explicit OS + managed SDK variables.
    // Preserve that allowlist, with the case-insensitive sorting Windows wants.
    let mut values=BTreeMap::<String,OsString>::new();
    for (key,value) in command.get_envs() {
        if let Some(value)=value {
            let key=key.to_str().filter(|key| key.is_ascii() && !key.contains('=') && !key.is_empty())
                .ok_or_else(||err("Invalid SDK review environment."))?;
            values.insert(key.to_ascii_uppercase(),value.to_owned());
        }
    }
    let mut block=Vec::new();
    for (key,value) in values {
        block.extend(key.encode_utf16()); block.push(b'=' as u16); block.extend(wide(&value)?);
    }
    if block.is_empty() { block.push(0); }
    block.push(0); Ok(block)
}

pub(super) fn review_licenses(command:Command,cancel:&AtomicBool,timeout:Duration)->Result<(),ProvisionError> {
    check_cancel(cancel)?;
    let exe=wide(command.get_program())?;
    let mut line=command_line(&command)?;
    let mut environment=environment_block(&command)?;
    let directory=wide(command.get_current_dir().ok_or_else(||err("SDK review requires application-owned working directory."))?.as_os_str())?;
    let mut title=wide(OsStr::new("LAP-auto - Official Android SDK license review"))?;
    // A new console, no inherited handles and no STARTF_USESTDHANDLES flag:
    // Windows allocates the real visible console input and output buffers.
    // The suspended child is assigned to our own kill-on-close job before
    // execution. We retain only direct process/job handles, never scan PIDs.
    unsafe {
        let job=OwnedHandle(CreateJobObjectW(ptr::null_mut(),ptr::null()));
        if job.0.is_null() { return Err(err("Could not create an owned SDK review process job.")); }
        let mut limits:JOBOBJECT_EXTENDED_LIMIT_INFORMATION=std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(job.0,JobObjectExtendedLimitInformation,
            &mut limits as *mut _ as _,std::mem::size_of_val(&limits) as u32)==0 {
            return Err(err("Could not protect the SDK review process job."));
        }
        let mut startup:STARTUPINFOW=std::mem::zeroed();
        startup.cb=std::mem::size_of_val(&startup) as u32; startup.lpTitle=title.as_mut_ptr();
        let mut process:PROCESS_INFORMATION=std::mem::zeroed();
        if CreateProcessW(exe.as_ptr(),line.as_mut_ptr(),ptr::null_mut(),ptr::null_mut(),0,
            CREATE_NEW_CONSOLE|CREATE_SUSPENDED|CREATE_UNICODE_ENVIRONMENT,
            environment.as_mut_ptr() as _,directory.as_ptr(),&mut startup,&mut process)==0 {
            return Err(err("Could not open the official SDK license review console."));
        }
        let child=OwnedHandle(process.hProcess); let primary_thread=OwnedHandle(process.hThread);
        if AssignProcessToJobObject(job.0,child.0)==0 {
            // Never leave a suspended unowned process behind.
            let _=TerminateProcess(child.0,1); return Err(err("Could not own the SDK license review process."));
        }
        if ResumeThread(primary_thread.0)==u32::MAX { return Err(err("Could not start the SDK license review process.")); }
        drop(primary_thread);
        let deadline=Instant::now()+timeout;
        loop {
            if check_cancel(cancel).is_err() || Instant::now()>=deadline {
                let _=TerminateJobObject(job.0,1); let _=WaitForSingleObject(child.0,1000);
                return if check_cancel(cancel).is_err() { Err(err("Official SDK license review cancelled.")) } else { Err(err("Official SDK license review timed out; retry when ready.")) };
            }
            match WaitForSingleObject(child.0,150) {
                WAIT_OBJECT_0 => {
                    let mut code=0;
                    if GetExitCodeProcess(child.0,&mut code)==0 || code!=0 {
                        return Err(err("Official SDK license review did not complete successfully. Retry and review the terms in the console."));
                    }
                    return Ok(());
                }
                WAIT_TIMEOUT => (),
                _ => return Err(err("Could not check the official SDK license review process.")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn quoting_is_independent_and_escapes_trailing_backslashes() {
        assert_eq!(String::from_utf16(&quote_windows_arg(OsStr::new("C:\\Program Files\\java\\")).unwrap()).unwrap(),"\"C:\\Program Files\\java\\\\\"");
        assert_eq!(String::from_utf16(&quote_windows_arg(OsStr::new("a\"b")).unwrap()).unwrap(),"\"a\\\"b\"");
        assert_eq!(String::from_utf16(&quote_windows_arg(OsStr::new("")).unwrap()).unwrap(),"\"\"");
    }
    #[test] fn environment_block_has_explicit_values_and_double_nul() {
        let mut c=Command::new("unused.exe"); c.env_clear().env("ANDROID_HOME","fixture").env("SystemRoot","C:\\Windows");
        let actual=environment_block(&c).unwrap();
        assert_eq!(String::from_utf16(&actual).unwrap(),"ANDROID_HOME=fixture\0SYSTEMROOT=C:\\Windows\0\0");
    }
}
