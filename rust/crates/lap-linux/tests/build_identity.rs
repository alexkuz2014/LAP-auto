//! Invoke the shipped executable, not an isolated comparison helper.
use std::process::Command;
#[test]
fn build_identity_is_not_read_from_user_environment_or_configuration(){
    let bin=env!("CARGO_BIN_EXE_lap-auto-linux");
    let expected=option_env!("GITHUB_SHA").filter(|s|s.len()==40 && s.bytes().all(|b|b.is_ascii_hexdigit()));
    let impostor=if expected.is_some_and(|v|v=="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"){"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}else{"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"};
    let check=|id:&str,additional:bool|{
        let mut c=Command::new(bin);
        c.env_clear().env("GITHUB_SHA",id).arg(format!("--check-build={id}"));
        if additional{c.arg("--start");}
        c.output().unwrap()
    };
    assert_eq!(check(impostor,false).status.code(),Some(2));
    assert_eq!(check("unknown",false).status.code(),Some(2));
    if let Some(exact)=expected { assert!(check(exact,false).status.success());assert_eq!(check(exact,true).status.code(),Some(2)); }
}
