//! Standalone offline-only checker; there is deliberately no launch mode.
use lap_multi_config::{read_multi_config_file,plan_multi_config,HostCapacity,HostAssessment};
use std::path::PathBuf;
use std::process::ExitCode;
const HELP:&str="lap-multi-check --check-multi FILE [--host-ram-mib N] [--host-logical-cores N] [--host-free-disk-gib N] [--json]\nChecks an explicitly selected local multi-AVD config, registrations and supplied capacity. Does not launch, authenticate, install, reserve resources or use the network. Host values are supplied estimates, not measured here. No token/account fields.\n";
fn main()->ExitCode{
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.len()==1 && (args[0]=="--help"||args[0]=="-h") {print!("{HELP}");return ExitCode::SUCCESS;}
    let mut path=None;let mut host=HostCapacity::default();let mut json=false;let mut args=args.into_iter();
    let invalid=||{eprintln!("Invalid checker arguments. Use --help. Unknown inputs are not echoed.");ExitCode::from(2)};
    while let Some(flag)=args.next(){
        match flag.to_str(){
            Some("--check-multi") if path.is_none()=>{let Some(value)=args.next()else{return invalid()};path=Some(PathBuf::from(value));}
            Some("--host-ram-mib") if host.ram_mib.is_none()=>{host.ram_mib=args.next().and_then(|v|v.to_str()?.parse().ok());if host.ram_mib.is_none(){return invalid()}}
            Some("--host-logical-cores") if host.logical_cpu_cores.is_none()=>{host.logical_cpu_cores=args.next().and_then(|v|v.to_str()?.parse().ok());if host.logical_cpu_cores.is_none(){return invalid()}}
            Some("--host-free-disk-gib") if host.free_disk_gib.is_none()=>{host.free_disk_gib=args.next().and_then(|v|v.to_str()?.parse().ok());if host.free_disk_gib.is_none(){return invalid()}}
            Some("--json") if !json=>json=true,
            _=>return invalid(),
        }
    }
    let Some(path)=path else{return invalid()};
    let plan=match read_multi_config_file(&path).and_then(|config|plan_multi_config(config,host)){
        Ok(value)=>value,Err(error)=>{eprintln!("Offline check failed: {error}");return ExitCode::from(2)}
    };
    let summary=plan.summary();
    if json {match serde_json::to_string_pretty(summary){Ok(value)=>println!("{value}"),Err(_)=>return ExitCode::from(2)}}
    else {
        println!("Offline check: {} distinct registered writable AVDs; selected RAM {} MiB / {} millicores; configured budget {} MiB / {} millicores.",summary.instance_count,summary.requested_guest_ram_mib,summary.requested_guest_cpu_millicores,summary.budget.ram_mib,summary.budget.cpu_millicores);
        println!("Conservative host estimate: {} MiB RAM, {} logical CPU cores, {} GiB available disk; assessment {:?}.",summary.recommended_host_ram_mib,summary.recommended_host_logical_cores,summary.estimated_free_disk_gib,summary.host_assessment);
        for warning in &summary.warnings {println!("Planning warning: {warning:?}")}
        println!("Configuration and AVD metadata checked only. No process, acceleration, device, authentication, or network verified. Actual performance is not guaranteed.");
    }
    if summary.host_assessment==HostAssessment::InsufficientForConfiguredBudget {ExitCode::from(3)}else{ExitCode::SUCCESS}
}
