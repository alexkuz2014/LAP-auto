use std::io::Write;
use std::process::{Command, Output, Stdio};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lap-routines"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

#[test]
fn actual_cli_demo_completes_verified_actions_and_exports_real_pixels() {
    let path = std::env::temp_dir().join(format!("lap-synthetic-cli-{}.ppm", std::process::id()));
    let output = cli(&[
        "demo",
        "--profile",
        "alice",
        "--approve-local-demo",
        "--preview-ppm",
        path.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{:?}", output);
    let text = stdout(&output);
    assert!(text.contains("observed=Some(Open) action=Some(OpenChecklist)"));
    assert!(text.contains("observed=Some(Review) action=Some(MarkReviewed)"));
    assert!(text.contains("observed=Some(Done) action=None status=Completed"));
    assert!(text.contains("result=Completed; synthetic_actions=2"));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        include_bytes!("../fixtures/done.ppm")
    );
    // Export path is explicit and create-new only.
    let duplicate = cli(&[
        "observe",
        "--profile",
        "alice",
        "--preview-ppm",
        path.to_str().unwrap(),
    ]);
    assert!(!duplicate.status.success());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        include_bytes!("../fixtures/done.ppm")
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn cli_requires_profile_and_approval_and_never_acts_on_bad_frames() {
    assert_eq!(cli(&["demo", "--profile", "alice"]).status.code(), Some(2));
    assert_eq!(
        cli(&["demo", "--approve-local-demo"]).status.code(),
        Some(2)
    );
    assert_eq!(
        cli(&["observe", "--profile", "alice", "--approve-local-demo"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        cli(&[
            "demo",
            "--profile",
            "alice",
            "--approve-local-demo",
            "--max-ticks",
            "65"
        ])
        .status
        .code(),
        Some(2)
    );
    let observed = cli(&["observe", "--profile", "alice"]);
    assert!(observed.status.success());
    assert!(stdout(&observed).contains("result=Observed(Open); synthetic_actions=0"));
    for (case, failure, count) in [
        ("blocked", "Blocked", 0),
        ("unknown", "UnknownScreen", 0),
        ("missing", "ObservationTimeout", 0),
        ("stalled", "VerificationTimeout", 1),
    ] {
        let out = cli(&[
            "demo",
            "--profile",
            "alice",
            "--approve-local-demo",
            "--case",
            case,
        ]);
        assert!(!out.status.success());
        assert!(stdout(&out).contains(&format!(
            "result=Failed({failure}); synthetic_actions={count}"
        )));
    }
}

fn interactive(text: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lap-routines"))
        .args([
            "demo",
            "--profile",
            "alice",
            "--approve-local-demo",
            "--interactive",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn interactive_cli_pause_resume_cancel_and_eof() {
    let done = interactive("step\npause\nstep\nresume\nstep\nstep\nstep\n");
    assert!(done.status.success());
    let text = stdout(&done);
    assert!(text.contains("tick=1 observed=None action=None status=Paused(VerifyOpen)"));
    assert!(text.contains("result=Completed; synthetic_actions=2"));
    let stopped = interactive("step\npause\ncancel\nstep\n");
    assert!(!stopped.status.success());
    assert!(stdout(&stopped).contains("result=Cancelled; synthetic_actions=1"));
    let eof = interactive("");
    assert!(!eof.status.success());
    assert!(stdout(&eof).contains("result=Cancelled; synthetic_actions=0"));
}
