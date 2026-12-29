use super::*;

fn fixture()->(tempfile::TempDir,MultiConfig){
    let temp=tempfile::tempdir().unwrap();let parent=fs::canonicalize(temp.path()).unwrap();
    let mut instances=Vec::new();
    for index in 1..=2 {
        let name=format!("Profile_{index}");let root=parent.join(format!("{name}.avd"));fs::create_dir(&root).unwrap();
        fs::write(parent.join(format!("{name}.ini")),format!("path={}\n",root.display())).unwrap();fs::write(root.join("config.ini"),"fixture=metadata\n").unwrap();
        // No contents of this symbolic guest data should be read or modified.
        fs::write(root.join("userdata-qemu.img"),b"guest-data-fixture").unwrap();
        instances.push(InstanceSpec{id:format!("instance_{index}"),avd_name:name,writable_avd_dir:root,memory_mb:3072,cpu_cores:2,expected_grpc_port:None});
    }
    (temp,MultiConfig{version:1,budget:BudgetConfig{ram_mib:8192,cpu_millicores:5000},instances})
}
fn encoded(config:&MultiConfig)->Vec<u8>{serde_json::to_vec(config).unwrap()}
fn error(config:&MultiConfig)->MultiConfigError{parse_multi_config(&encoded(config)).err().unwrap()}
fn approval()->Vec<String>{vec!["instance_1".into(),"instance_2".into()]}

#[test] fn strict_json_and_secret_fields_rejected_without_echo(){
    let (_temp,config)=fixture();assert!(parse_multi_config(&encoded(&config)).is_ok());
    let mut value=serde_json::to_value(&config).unwrap();value["owner_id"]=serde_json::json!(123);value["bot_token"]=serde_json::json!("MOCK_PRIVATE_TOKEN");
    let e=parse_multi_config(&serde_json::to_vec(&value).unwrap()).err().unwrap();assert_eq!(e,MultiConfigError::InvalidJson);assert!(!e.to_string().contains("MOCK_PRIVATE_TOKEN"));
    let mut value=serde_json::to_value(&config).unwrap();value["instances"][0]["google_account"]=serde_json::json!("private@example.invalid");
    assert_eq!(parse_multi_config(&serde_json::to_vec(&value).unwrap()).err(),Some(MultiConfigError::InvalidJson));
    let raw=String::from_utf8(encoded(&config)).unwrap().replacen("\"version\":1","\"version\":1,\"version\":1",1);
    assert_eq!(parse_multi_config(raw.as_bytes()).err(),Some(MultiConfigError::InvalidJson));
    assert_eq!(parse_multi_config(&vec![b' ';MAX_CONFIG_BYTES+1]).err(),Some(MultiConfigError::ConfigTooLarge));
}
#[test] fn bounds_distinct_ids_names_ports_and_sum_budget(){
    let (_temp,c)=fixture();let mut x=c.clone();x.version=2;assert_eq!(error(&x),MultiConfigError::UnsupportedVersion);
    let mut x=c.clone();x.instances.pop();assert_eq!(error(&x),MultiConfigError::InvalidInstanceCount);
    let mut x=c.clone();x.instances=vec![x.instances[0].clone();6];assert_eq!(error(&x),MultiConfigError::InvalidInstanceCount);
    let mut x=c.clone();x.instances[1].id=x.instances[0].id.clone();assert_eq!(error(&x),MultiConfigError::DuplicateId);
    let mut x=c.clone();x.instances[1].id="--start".into();assert_eq!(error(&x),MultiConfigError::InvalidId);
    let mut x=c.clone();x.instances[1].avd_name=x.instances[0].avd_name.to_ascii_lowercase();assert_eq!(error(&x),MultiConfigError::DuplicateAvdName);
    let mut x=c.clone();x.instances[1].avd_name="other/avd".into();assert_eq!(error(&x),MultiConfigError::InvalidAvdName);
    let mut x=c.clone();x.instances[1].expected_grpc_port=Some(0);assert_eq!(error(&x),MultiConfigError::InvalidPort);
    let mut x=c.clone();for i in &mut x.instances{i.expected_grpc_port=Some(8500)}assert_eq!(error(&x),MultiConfigError::DuplicatePort);
    let mut x=c.clone();x.instances[1].memory_mb=1024;assert_eq!(error(&x),MultiConfigError::InvalidResourceRequest);
    let mut x=c.clone();x.instances[1].cpu_cores=5;assert_eq!(error(&x),MultiConfigError::InvalidResourceRequest);
    let mut x=c.clone();x.budget.ram_mib=4096;assert_eq!(error(&x),MultiConfigError::BudgetExceeded);
    let mut x=c.clone();x.budget.cpu_millicores=3000;assert_eq!(error(&x),MultiConfigError::BudgetExceeded);
    let mut x=c.clone();x.instances[1].writable_avd_dir=x.instances[0].writable_avd_dir.join("nested.avd");assert_eq!(error(&x),MultiConfigError::DuplicateOrOverlappingRoot);
}
#[test] fn plan_and_exact_approval_recheck_all_registrations(){
    let (_temp,c)=fixture();let plan=plan_multi_config(c.clone(),HostCapacity::default()).unwrap();
    assert_eq!(plan.summary().instance_count,2);assert_eq!(plan.summary().requested_guest_ram_mib,6144);assert_eq!(plan.summary().requested_guest_cpu_millicores,4000);
    assert_eq!(plan.summary().recommended_host_ram_mib,12288);assert_eq!(plan.summary().recommended_host_logical_cores,6);assert_eq!(plan.summary().estimated_free_disk_gib,34);
    assert_eq!(plan.summary().host_assessment,HostAssessment::Unmeasured);
    let owner=OwnerId::new(1).unwrap();assert_eq!(plan.approve(owner,&[]).err(),Some(MultiConfigError::ApprovalMismatch));
    assert_eq!(plan.approve(owner,&["instance_1".into(),"instance_1".into()]).err(),Some(MultiConfigError::ApprovalMismatch));
    assert_eq!(plan.approve(owner,&["instance_1".into(),"missing".into()]).err(),Some(MultiConfigError::ApprovalMismatch));
    let input=plan.approve(owner,&approval()).unwrap();assert_eq!(input.limits.max_slots,2);assert_eq!(input.instances[0].owner,owner);assert_eq!(input.instances[0].resources.cpu_millicores,2000);
    assert_eq!(input.instances[0].avd_root,fs::canonicalize(&c.instances[0].writable_avd_dir).unwrap());
    assert_eq!(fs::read(c.instances[0].writable_avd_dir.join("userdata-qemu.img")).unwrap(),b"guest-data-fixture");
    let ini=c.instances[0].writable_avd_dir.parent().unwrap().join("Profile_1.ini");
    fs::write(ini,format!("path={}\n",c.instances[1].writable_avd_dir.display())).unwrap();
    assert_eq!(plan.approve(owner,&approval()).err(),Some(MultiConfigError::ChangedRegistration));
}
#[test] fn host_estimates_and_known_budget_shortfall(){
    let (_temp,c)=fixture();let host=HostCapacity{ram_mib:Some(4096),logical_cpu_cores:Some(4),free_disk_gib:Some(100)};
    let plan=plan_multi_config(c.clone(),host).unwrap();assert_eq!(plan.summary().host_assessment,HostAssessment::InsufficientForConfiguredBudget);
    assert_eq!(plan.approve(OwnerId::new(1).unwrap(),&approval()).err(),Some(MultiConfigError::HostInsufficient));
    let host=HostCapacity{ram_mib:Some(8192),logical_cpu_cores:Some(5),free_disk_gib:Some(10)};
    let plan=plan_multi_config(c.clone(),host).unwrap();assert_eq!(plan.summary().host_assessment,HostAssessment::BelowRecommended);
    assert!(plan.approve(OwnerId::new(1).unwrap(),&approval()).is_ok());
    let host=HostCapacity{ram_mib:Some(16384),logical_cpu_cores:Some(8),free_disk_gib:Some(100)};
    assert_eq!(plan_multi_config(c,host).unwrap().summary().host_assessment,HostAssessment::WithinPlanningEstimate);
}
#[test] fn relative_registration_and_missing_config_rejected(){
    let (_temp,c)=fixture();let ini=c.instances[0].writable_avd_dir.parent().unwrap().join("Profile_1.ini");
    fs::write(&ini,"path=Profile_1.avd\n").unwrap();assert_eq!(plan_multi_config(c.clone(),HostCapacity::default()).err(),Some(MultiConfigError::InvalidRegistration));
    fs::write(&ini,format!("path={}\n",c.instances[0].writable_avd_dir.display())).unwrap();
    fs::remove_file(c.instances[0].writable_avd_dir.join("config.ini")).unwrap();assert_eq!(plan_multi_config(c,HostCapacity::default()).err(),Some(MultiConfigError::InvalidRegistration));
}
#[cfg(unix)]
#[test] fn symlink_config_and_avd_root_rejected(){
    use std::os::unix::fs::symlink;
    let (temp,mut c)=fixture();let path=temp.path().join("multi.json");fs::write(&path,encoded(&c)).unwrap();
    assert!(read_multi_config_file(&path).is_ok());let link=temp.path().join("link.json");symlink(&path,&link).unwrap();assert_eq!(read_multi_config_file(&link).err(),Some(MultiConfigError::InvalidFile));
    let avd_alias=temp.path().join("alias.avd");symlink(&c.instances[0].writable_avd_dir,&avd_alias).unwrap();c.instances[0].writable_avd_dir=avd_alias;
    assert_eq!(plan_multi_config(c,HostCapacity::default()).err(),Some(MultiConfigError::InvalidAvdPath));
}
