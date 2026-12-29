use super::*;
use command_group::CommandGroup;
use sha2::{Digest, Sha256};
use std::os::windows::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const PACKAGE_TIMEOUT: Duration = Duration::from_secs(60 * 45);
const LICENSE_TIMEOUT: Duration = Duration::from_secs(60 * 20);
const TOOL_TIMEOUT: Duration = Duration::from_secs(60);
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn create_private_dir(path: &Path) -> Result<(), ProvisionError> {
    if path.exists() || fs::symlink_metadata(path).is_ok() {
        if !real_dir(path) { return Err(err("Managed setup directory is not a regular directory; refusing to overwrite it.")); }
    } else {
        fs::create_dir(path).map_err(|_| err("Could not create managed setup directory."))?;
        if !real_dir(path) { return Err(err("Could not validate managed setup directory.")); }
    }
    Ok(())
}
fn commandline_tools(config: &ProvisionConfig) -> PathBuf { config.sdk_root.join("cmdline-tools").join("latest") }
fn tools_complete(tools: &Path) -> bool {
    real_dir(tools) && real_dir(&tools.join("lib")) && real_dir(&tools.join("bin"))
        && real_file(&tools.join("lib").join("sdkmanager-classpath.jar"))
        && real_file(&tools.join("lib").join("avdmanager-classpath.jar"))
        && real_file(&tools.join("bin").join("sdkmanager.bat"))
        && real_file(&tools.join("bin").join("avdmanager.bat"))
        && real_file(&tools.join("source.properties"))
}

// Only the two checked-in official URLs can be requested. No redirects,
// insecure TLS, arbitrary repositories, credentials or user-supplied URLs.
fn download(config: &ProvisionConfig, artifact: ArchiveKind, cancel: &AtomicBool, progress: &impl Fn(ProvisionEvent)) -> Result<tempfile::NamedTempFile, ProvisionError> {
    let mut file = tempfile::NamedTempFile::new_in(&config.sdk_root).map_err(|_| err("Could not create temporary SDK download."))?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| err("Could not create SDK download worker."))?;
    emit(progress,"download",format!("Downloading pinned official {}.", artifact.label()));
    runtime.block_on(async {
        let client = reqwest::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
            .no_proxy().connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(15 * 60)).build().map_err(|_| err("Could not create HTTPS SDK downloader."))?;
        let mut response = client.get(artifact.url()).send().await.map_err(|_| err("Official vendor download failed; retry later."))?;
        if !response.status().is_success() || response.url().as_str() != artifact.url()
            || response.content_length().is_some_and(|length| length == 0 || length > MAX_DOWNLOAD) {
            return Err(err("Official vendor download response was invalid or oversized."));
        }
        let expected = response.content_length();
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut reported = 0u64;
        loop {
            check_cancel(cancel)?;
            // Short polling intervals make cancellation responsive while the
            // HTTP response is pending. Reqwest bounds idle and total time.
            let chunk = match tokio::time::timeout(Duration::from_millis(250), response.chunk()).await {
                Err(_) => continue,
                Ok(Err(_)) => return Err(err("Official vendor download was interrupted; retry later.")),
                Ok(Ok(chunk)) => chunk,
            };
            let Some(chunk) = chunk else { break; };
            total = total.saturating_add(chunk.len() as u64);
            if total > MAX_DOWNLOAD { return Err(err("Official vendor download exceeded the size limit.")); }
            hasher.update(&chunk);
            file.write_all(&chunk).map_err(|_| err("Could not save SDK download; check free disk space."))?;
            if total - reported >= 4 * 1024 * 1024 {
                reported = total;
                emit(progress,"download",format!("Downloaded {} MiB of official installation archive.", total / (1024*1024)));
            }
        }
        if total == 0 || expected.is_some_and(|length| length != total) { return Err(err("Official vendor download was incomplete.")); }
        check_cancel(cancel)?;
        if !checksum_matches(&format!("{:x}", hasher.finalize()), artifact.checksum()) { return Err(err("Official download SHA-256 verification failed. Nothing was extracted or run.")); }
        file.as_file_mut().sync_all().map_err(|_| err("Could not sync verified SDK download."))?;
        Ok(())
    })?;
    file.as_file_mut().seek(SeekFrom::Start(0)).map_err(|_| err("Could not reopen verified SDK download."))?;
    Ok(file)
}

fn ensure_tools(config: &ProvisionConfig, cancel: &AtomicBool, progress: &impl Fn(ProvisionEvent)) -> Result<(), ProvisionError> {
    let parent = config.sdk_root.join("cmdline-tools");
    create_private_dir(&parent)?;
    let target = commandline_tools(config);
    if target.exists() || fs::symlink_metadata(&target).is_ok() {
        if !tools_complete(&target) || read_small(&target.join(PIN_MARKER)).as_deref().map(str::trim) != Some(TOOLS_SHA256) {
            return Err(err("Existing managed command-line tools are incomplete or not verified. Nothing was overwritten."));
        }
        emit(progress,"tools","Reusing previously verified official command-line tools.");
        return Ok(());
    }
    let mut archive = download(config,ArchiveKind::Tools,cancel,progress)?;
    emit(progress,"verify","SHA-256 verified. Extracting into a temporary application-owned directory.");
    let staging = tempfile::Builder::new().prefix("tools-stage-").tempdir_in(&parent).map_err(|_| err("Could not create temporary SDK extraction directory."))?;
    let extracted = extract_archive_kind(archive.as_file_mut(), staging.path(), cancel, ArchiveKind::Tools)?;
    if !tools_complete(&extracted) { return Err(err("Verified ZIP did not contain the expected official SDK tools layout.")); }
    let marker = extracted.join(PIN_MARKER);
    OpenOptions::new().write(true).create_new(true).open(marker).and_then(|mut file| file.write_all(TOOLS_SHA256.as_bytes()))
        .map_err(|_| err("Could not mark verified SDK tools."))?;
    check_cancel(cancel)?;
    if target.exists() || fs::symlink_metadata(&target).is_ok() { return Err(err("Managed SDK tools already appeared; retry safely.")); }
    fs::rename(extracted,target).map_err(|_| err("Could not install verified SDK tools."))?;
    Ok(())
}

fn ensure_java(config: &ProvisionConfig, cancel: &AtomicBool, progress: &impl Fn(ProvisionEvent)) -> Result<PathBuf, ProvisionError> {
    let base = config.sdk_root.parent().ok_or_else(|| err("Invalid managed Java directory."))?;
    let target = base.join(JAVA_LOCAL_DIR);
    if fs::symlink_metadata(&target).is_ok() {
        if !real_dir(&target) || java_at(&target).is_none() || read_small(&target.join(PIN_MARKER)).as_deref().map(str::trim) != Some(JAVA_SHA256) {
            return Err(err("Existing app-local Java is incomplete or unverified. It was not overwritten; configure an existing Java 17+ JDK instead."));
        }
        return Ok(target);
    }
    emit(progress,"java","Java 17+ was not found. Preparing official pinned Amazon Corretto 17 in the application-owned directory (no system installation).");
    let mut archive = download(config, ArchiveKind::Java, cancel, progress)?;
    let staging = tempfile::Builder::new().prefix("java-stage-").tempdir_in(base).map_err(|_| err("Could not create temporary Java extraction directory."))?;
    let extracted = extract_archive_kind(archive.as_file_mut(), staging.path(), cancel, ArchiveKind::Java)?;
    if java_at(&extracted).is_none() || read_small(&extracted.join("release")).and_then(|text| java_major(&text)) != Some(17) {
        return Err(err("Verified Corretto archive did not contain the expected Java 17 runtime."));
    }
    OpenOptions::new().create_new(true).write(true).open(extracted.join(PIN_MARKER)).and_then(|mut file| file.write_all(JAVA_SHA256.as_bytes()))
        .map_err(|_| err("Could not mark verified app-local Java archive."))?;
    check_cancel(cancel)?;
    if fs::symlink_metadata(&target).is_ok() { return Err(err("App-local Java already appeared; retry safely.")); }
    fs::rename(extracted,&target).map_err(|_| err("Could not install verified app-local Java."))?;
    emit(progress,"java","Verified app-local Corretto 17 is ready.");
    Ok(target)
}

fn sanitize_env(command: &mut Command) {
    // Build an explicit environment rather than passing unrelated app or
    // developer secrets to the SDK/JVM. Keep only ordinary OS paths needed
    // by native binaries. Managed Android/Java vars are added below.
    command.env_clear();
    for key in ["SystemRoot", "windir", "SystemDrive", "TEMP", "TMP", "USERPROFILE",
        "LOCALAPPDATA", "APPDATA", "ProgramData", "COMPUTERNAME", "USERNAME", "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE", "PATH", "OS", "HOMEDRIVE", "HOMEPATH", "ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(value) = std::env::var_os(key) { command.env(key,value); }
    }
}
fn java_command(config: &ProvisionConfig, java_home: &Path, avdmanager: bool) -> Command {
    let tools = commandline_tools(config);
    // Invoke the same Java entry points / classpath jars / toolsdir property
    // as the official launchers without cmd.exe or shell interpolation.
    // AOSP tools/base sdklib/BUILD (531e992b25953bc39c29c3958104471fc8b7ffcc).
    let (property, jar, class) = if avdmanager {
        ("-Dcom.android.sdkmanager.toolsdir=", "avdmanager-classpath.jar", "com.android.sdklib.tool.AvdManagerCli")
    } else {
        ("-Dcom.android.sdklib.toolsdir=", "sdkmanager-classpath.jar", "com.android.sdklib.tool.sdkmanager.SdkManagerCli")
    };
    let mut prop = std::ffi::OsString::from(property); prop.push(&tools);
    let mut command = Command::new(java_home.join("bin").join("java.exe"));
    command.arg(prop).arg("-classpath").arg(tools.join("lib").join(jar)).arg(class);
    // The isolated Android user directory prevents user SDK update-site files
    // or other AVD settings from influencing this managed installation.
    sanitize_env(&mut command);
    command.current_dir(&config.sdk_root)
        .env("JAVA_HOME",java_home).env("ANDROID_HOME",&config.sdk_root).env("ANDROID_SDK_ROOT",&config.sdk_root)
        .env("ANDROID_USER_HOME",config.sdk_root.join("user")).env("ANDROID_AVD_HOME",&config.avd_root);
    if !avdmanager {
        let mut sdk = std::ffi::OsString::from("--sdk_root="); sdk.push(&config.sdk_root);
        command.arg(sdk);
    }
    command
}

fn wait_child(mut command: Command, interactive: bool, cancel: &AtomicBool, timeout: Duration, default_no: bool) -> Result<(), ProvisionError> {
    check_cancel(cancel)?;
    // Additional licenses run in the actual official tool's visible console;
    // never synthesize yes, never capture or forward license text/user input.
    if interactive {
        if default_no { return Err(err("Interactive license review cannot be given automated input.")); }
        return super::windows_console::review_licenses(command, cancel, timeout);
    }
    command.stdin(if default_no { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = command.group().creation_flags(CREATE_NO_WINDOW).kill_on_drop(true).spawn().map_err(|_| err("Could not start official Android SDK tool."))?;
    if default_no {
        // Only avdmanager's optional custom hardware profile prompt; never
        // used for SDK licenses or package installation.
        let result = child.inner().stdin.take().ok_or_else(|| err("Could not configure AVD creation input."))?.write_all(b"no\n");
        if result.is_err() { let _ = child.kill(); return Err(err("Could not complete default AVD profile selection.")); }
    }
    let deadline = Instant::now()+timeout;
    loop {
        if check_cancel(cancel).is_err() || Instant::now() >= deadline {
            let _ = child.kill(); let _ = child.wait();
            return if cancel.load(Ordering::Acquire) { Err(err("Provisioning cancelled. You can retry without wiping AVD data.")) }
                else { Err(err("Official SDK tool timed out; retry safely.")) };
        }
        match child.try_wait().map_err(|_| err("Could not check official SDK tool."))? {
            Some(status) if status.success() => return Ok(()),
            Some(_) => return Err(err("Official SDK tool failed. Review the licenses, network, Java version and free disk space, then retry.")),
            None => thread::sleep(Duration::from_millis(150)),
        }
    }
}
fn accel_ok(output: &[u8]) -> bool {
    // Official emulator -accel-check prints 'accel:\n0\n<message>\naccel'.
    // Accept only a successful numeric code, not a substring like "usable"
    // which also appears in failure descriptions. No raw host details logged.
    let Ok(text) = std::str::from_utf8(output) else { return false };
    let mut lines = text.lines().map(str::trim);
    lines.next()==Some("accel:") && lines.next()==Some("0")
}
fn check_accel(runtime: &ProvisionedRuntime, cancel: &AtomicBool) -> Result<(), ProvisionError> {
    check_cancel(cancel)?;
    // Capture only a bounded diagnostic, no device start. Tokio pipe reading
    // prevents deadlocks and drop terminates just the process we launched.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| err("Could not create acceleration-check worker."))?;
    rt.block_on(async {
        use tokio::io::AsyncReadExt;
        let mut command = Command::new(&runtime.emulator_path);
        command.arg("-accel-check").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        sanitize_env(&mut command);
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
        let mut command = tokio::process::Command::from(command); command.kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| err("Could not check Android emulator acceleration."))?;
        let mut stdout = child.stdout.take().ok_or_else(|| err("Could not read acceleration-check output."))?.take(8193);
        let mut bytes=Vec::new();
        let result=tokio::time::timeout(Duration::from_secs(15), async {
            stdout.read_to_end(&mut bytes).await.map_err(|_| err("Could not read acceleration-check output."))?;
            if bytes.len()>8192 { return Err(err("Unexpectedly large acceleration-check output.")); }
            let status=child.wait().await.map_err(|_| err("Could not check Android emulator acceleration."))?;
            if !status.success() || !accel_ok(&bytes) { return Err(err("Hardware acceleration is unavailable. Enable Windows Hypervisor Platform / BIOS virtualization and restart Windows; see Android's official acceleration guide.")); }
            check_cancel(cancel)
        }).await.map_err(|_| err("Android emulator acceleration check timed out."))?;
        result
    })
}

pub(super) fn provision_windows(config: &ProvisionConfig, plan: ProvisionPlan, cancel: &AtomicBool, progress: &impl Fn(ProvisionEvent)) -> Result<ProvisionedRuntime,ProvisionError> {
    if let Some(runtime) = plan.existing_runtime {
        emit(progress,"acceleration","Checking acceleration for the existing Android runtime.");
        check_accel(&runtime,cancel)?;
        emit(progress,"ready","Existing Android SDK and AVD are ready; nothing was installed.");
        return Ok(runtime);
    }
    if !cfg!(target_arch="x86_64") { return Err(err("This managed setup supports Windows x64 only; use an existing compatible Android SDK/AVD on other architectures.")); }
    if !config.review_licenses { return Err(err("Review and accept the Android SDK download terms and allow the official interactive license review first.")); }
    let base = managed_base()?;
    if config.sdk_root != base.join("sdk") || config.avd_root != base.join("avd") { return Err(err("Managed provisioning is confined to the application-owned LocalAppData SDK and AVD directories.")); }
    check_cancel(cancel)?;
    create_private_dir(&base)?; create_private_dir(&config.sdk_root)?; create_private_dir(&config.avd_root)?;
    // Exclusive Windows file sharing provides a crash-safe process lock. The
    // empty file may remain after exit; the OS releases its handle automatically.
    let lock_path = base.join("provision.lock");
    if fs::symlink_metadata(&lock_path).is_ok() && !real_file(&lock_path) { return Err(err("Managed setup lock is not a regular file.")); }
    let _lock = OpenOptions::new().write(true).create(true).share_mode(0).open(&lock_path)
        .map_err(|_| err("Managed provisioning is already running. Close other setup windows before retrying."))?;
    for name in ["user", "licenses", "emulator", "system-images", "cmdline-tools"] {
        let path=config.sdk_root.join(name);
        if fs::symlink_metadata(&path).is_ok() && !real_dir(&path) { return Err(err("Managed SDK contains an unsafe directory; refusing setup.")); }
    }
    create_private_dir(&config.sdk_root.join("user"))?;
    let java = match plan.java_home { Some(java) => java, None => ensure_java(config,cancel,progress)? };
    ensure_tools(config,cancel,progress)?;
    // User must see and choose every package license prompt. The install step
    // has stdin closed; unread/declined licenses cannot be blindly accepted.
    emit(progress,"licenses","An official SDK Manager console will open. Read each license and accept only terms you choose; no answers are automated.");
    let mut licenses=java_command(config,&java,false); licenses.arg("--licenses");
    wait_child(licenses,true,cancel,LICENSE_TIMEOUT,false)?;
    emit(progress,"packages","Installing official Android Emulator and Google Play Android 15 (x86_64). This may take several minutes.");
    let mut install=java_command(config,&java,false); install.args(["--install","--channel=0","emulator",PLAY_IMAGE]);
    wait_child(install,false,cancel,PACKAGE_TIMEOUT,false)?;
    let emulator=emulator_at(&config.sdk_root).ok_or_else(|| err("Official SDK Manager did not install the Android Emulator."))?;
    if !real_file(&config.sdk_root.join("system-images/android-35/google_apis_playstore/x86_64/system.img")) { return Err(err("Official SDK Manager did not install the requested Google Play system image.")); }
    let runtime=ProvisionedRuntime{emulator_path:emulator,avd_name:MANAGED_AVD.into(),avd_root:Some(config.avd_root.clone())};
    emit(progress,"acceleration","Checking official emulator hardware acceleration."); check_accel(&runtime,cancel)?;
    if runtime_at(&config.sdk_root,&config.avd_root,MANAGED_AVD).is_none() {
        // Never overwrite or force-recreate a profile. Preserve interrupted or
        // different existing data for explicit user inspection/recovery.
        if fs::symlink_metadata(config.avd_root.join(format!("{MANAGED_AVD}.ini"))).is_ok() || fs::symlink_metadata(config.avd_root.join(format!("{MANAGED_AVD}.avd"))).is_ok() { return Err(err("An existing LAP_Auto AVD is incomplete or incompatible. It was not overwritten or wiped.")); }
        emit(progress,"avd","Creating the application-owned LAP_Auto Google Play AVD.");
        let mut avd=java_command(config,&java,true); avd.args(["create","avd","-n",MANAGED_AVD,"-k",PLAY_IMAGE]);
        wait_child(avd,false,cancel,TOOL_TIMEOUT,true)?;
    }
    let verified=runtime_at(&config.sdk_root,&config.avd_root,MANAGED_AVD).ok_or_else(|| err("Official AVD Manager did not create a verified LAP_Auto profile. Existing data was preserved."))?;
    emit(progress,"ready","Official Google Play Android runtime prepared. No Google account sign-in or game installation was performed.");
    Ok(verified)
}

/// Separate explicitly selected managed profiles. The same per-user SDK and
/// exact official Play image are reused; no SDK updates if verified ready.
pub(super) fn provision_many(config:&ProvisionConfig,specs:&[ManagedAvdSpec],cancel:&AtomicBool,progress:&impl Fn(ProvisionEvent))->Result<Vec<ManagedAvdInstance>,ProvisionError>{
    use super::multi::{managed_instance,validate_plan_for_provisioning,verified_managed_sdk};
    if !cfg!(target_arch="x86_64") { return Err(err("Managed multi-AVD setup supports Windows x64 only.")); }
    let base=managed_base()?;
    if config.sdk_root!=base.join("sdk") || config.avd_root!=base.join("avd") { return Err(err("Multi-AVD setup is confined to the application-owned LocalAppData SDK and AVD directories.")); }
    check_cancel(cancel)?;
    // Validate all selected names and profile conflicts before any setup work.
    let plan=plan_managed_avds(config,specs)?;
    validate_plan_for_provisioning(config,&plan)?;
    create_private_dir(&base)?;create_private_dir(&config.sdk_root)?;create_private_dir(&config.avd_root)?;
    let lock_path=base.join("provision.lock");
    if fs::symlink_metadata(&lock_path).is_ok() && !real_file(&lock_path) {return Err(err("Managed setup lock is not a regular file."));}
    let _lock=OpenOptions::new().write(true).create(true).share_mode(0).open(&lock_path)
        .map_err(|_|err("Managed provisioning is already running. Close other setup windows before retrying."))?;
    let plan=plan_managed_avds(config,specs)?; // revalidate under the same lock as single-AVD setup
    validate_plan_for_provisioning(config,&plan)?;
    let fresh=plan.entries.iter().any(|entry|matches!(entry.action,ManagedAvdAction::CreateFresh));
    if !plan.sdk_ready {
        // Do not repair/update an incomplete SDK under existing managed AVDs
        // that may contain accounts or currently be in use. The user can stop
        // devices and use first-run SDK setup explicitly before retrying.
        let mut existing=fs::read_dir(&config.avd_root).map_err(|_|err("Could not check the app-owned AVD directory."))?;
        if existing.next().is_some() {return Err(err("The managed SDK is incomplete or unverified while existing AVD data is present. Stop devices and complete managed SDK setup separately; no AVD data was changed."));}
    }
    for name in ["user","licenses","emulator","system-images","system-images/android-35","system-images/android-35/google_apis_playstore","system-images/android-35/google_apis_playstore/x86_64","cmdline-tools","cmdline-tools/latest","cmdline-tools/latest/bin","cmdline-tools/latest/lib"] {
        let path=config.sdk_root.join(name);
        if fs::symlink_metadata(&path).is_ok() && !real_dir(&path) {return Err(err("Managed SDK contains an unsafe directory; refusing setup."));}
    }
    let java=if fresh || !plan.sdk_ready {
        create_private_dir(&config.sdk_root.join("user"))?;
        Some(match java_candidates(config).iter().find_map(|candidate|java_at(candidate)){
            Some(java)=>java,None=>ensure_java(config,cancel,progress)?,
        })
    }else{None};
    if !plan.sdk_ready {
        // Initial empty managed installation follows the same official review
        // gates, without creating an unsolicited default LAP_Auto profile.
        let java=java.as_deref().ok_or_else(||err("Could not prepare Java SDK tools."))?;
        ensure_tools(config,cancel,progress)?;
        emit(progress,"licenses","An official SDK Manager console will open. Review each package license yourself; no answers are automated.");
        let mut licenses=java_command(config,java,false);licenses.arg("--licenses");
        wait_child(licenses,true,cancel,LICENSE_TIMEOUT,false)?;
        emit(progress,"packages","Installing official Android Emulator and Google Play Android 15 (x86_64), once for all selected profiles.");
        let mut install=java_command(config,java,false);install.args(["--install","--channel=0","emulator",PLAY_IMAGE]);
        wait_child(install,false,cancel,PACKAGE_TIMEOUT,false)?;
        if !verified_managed_sdk(config){return Err(err("Official SDK package metadata or Google Play system image did not verify; no AVD profiles were created."));}
    }else{emit(progress,"sdk","Reusing verified app-owned SDK and Google Play image without download or update.");}
    let emulator=emulator_at(&config.sdk_root).ok_or_else(||err("Managed Android Emulator executable not found."))?;
    let acceleration_runtime=ProvisionedRuntime{emulator_path:emulator,avd_name:specs[0].name.clone(),avd_root:Some(config.avd_root.clone())};
    emit(progress,"acceleration","Checking official emulator hardware acceleration before preparing selected profiles.");
    check_accel(&acceleration_runtime,cancel)?;
    // One explicit profile at a time; no credential transfer, clones, wipes,
    // force-overwrite flags, live guest boot, or auto-login. On interruption
    // completed profiles remain valid and can be reused by the next batch.
    let mut result=Vec::with_capacity(specs.len());
    for spec in specs {
        check_cancel(cancel)?;
        let one=plan_managed_avds(config,std::slice::from_ref(spec))?;
        match &one.entries[0].action {
            ManagedAvdAction::ReuseExisting(_)=>emit(progress,"avd",format!("Reusing selected AVD {} without changing its data.",spec.name)),
            ManagedAvdAction::BlockedConflict=>return Err(err("A selected managed AVD became conflicting during setup; existing data preserved.")),
            ManagedAvdAction::CreateFresh=>{
                let java=java.as_deref().ok_or_else(||err("Java is required to create a fresh AVD."))?;
                emit(progress,"avd",format!("Creating a fresh independent Google Play AVD: {}.",spec.name));
                let mut avd=java_command(config,java,true);
                // Official avdmanager options -n/-k/-d/-p; Pixel 6 is an
                // official normal Play-capable SDK profile (AOSP CLI tests).
                // Explicit -p confines data to the app-owned AVD root.
                let path=config.avd_root.join(format!("{}.avd",spec.name));
                avd.args(["create","avd","-n",spec.name.as_str(),"-k",PLAY_IMAGE,"-d","pixel_6","-p"]).arg(path);
                // AOSP AvdManagerCli.createAvd: an explicit device profile
                // skips the custom hardware prompt. Close stdin; no canned
                // responses whatsoever for this multi-profile flow.
                wait_child(avd,false,cancel,TOOL_TIMEOUT,false)?;
            }
        }
        let instance=managed_instance(config,spec)?;
        if result.iter().any(|prior:&ManagedAvdInstance|prior.writable_avd_dir==instance.writable_avd_dir) {return Err(err("Two selected AVDs resolved to the same writable data directory; refusing the batch."));}
        result.push(instance);
    }
    emit(progress,"ready",format!("Prepared {} independent selected AVDs. Sign in separately using each official Android UI; no account data was copied.",result.len()));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn acceleration_parser_requires_numeric_success() {
        assert!(accel_ok(b"accel:\r\n0\r\nWHPX is installed and usable.\r\naccel\r\n"));
        assert!(!accel_ok(b"accel:\n1\nWHPX not usable\naccel\n"));
        assert!(!accel_ok(b"0\n"));
    }
    #[test] fn sdk_command_env_has_only_explicit_requirements() {
        let mut command = Command::new("unused-java.exe");
        command.env("BOT_TOKEN","fake-only").env("JAVA_TOOL_OPTIONS","fake-only");
        sanitize_env(&mut command);
        assert!(!command.get_envs().any(|(key,value)| value.is_some() && (key == "BOT_TOKEN" || key == "JAVA_TOOL_OPTIONS")));
    }
}
