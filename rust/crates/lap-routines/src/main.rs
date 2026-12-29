use lap_routines::{Consent, Limits, Profile, Runner, Scenario, Status, SyntheticPanel, Tick};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
LAP offline synthetic routine demo. It does not read or control any other app.
Usage:
  lap-routines observe --profile NAME [OPTIONS]
  lap-routines demo --profile NAME --approve-local-demo [OPTIONS]

Options:
  --case normal|blocked|unknown|missing|delayed|stalled|blocked-after-open
  --interactive            step, pause, resume, cancel via stdin; EOF cancels
  --preview-ppm PATH       save the final synthetic panel as a new PPM file
  --max-ticks 1..64       default 16 active observations/steps
  --retries 0..8          default 2 observation retries per stage
  --help

The demo changes only its own in-process training panel, never Android, a game,
Telegram, credentials, or live user data. Observation mode cannot mutate pixels.
";

struct Args {
    profile: Profile,
    consent: Consent,
    scenario: Scenario,
    limits: Limits,
    interactive: bool,
    preview: Option<PathBuf>,
}

fn next_value(
    args: &mut impl Iterator<Item = std::ffi::OsString>,
) -> Result<std::ffi::OsString, &'static str> {
    let value = args.next().ok_or("missing option value")?;
    if value.to_string_lossy().starts_with("--") {
        return Err("missing option value");
    }
    Ok(value)
}

fn parse(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Option<Args>, &'static str> {
    let Some(command) = args.next() else {
        return Ok(None);
    };
    if command == "--help" || command == "-h" {
        return if args.next().is_none() {
            Ok(None)
        } else {
            Err("unexpected option")
        };
    }
    let consent = if command == "demo" {
        Consent::SyntheticActions
    } else if command == "observe" {
        Consent::ObserveOnly
    } else {
        return Err("unknown command");
    };
    let mut profile = None;
    let mut scenario = None;
    let mut max_ticks = None;
    let mut retries = None;
    let mut interactive = false;
    let mut approved = false;
    let mut preview = None;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--profile") if profile.is_none() => {
                profile = Some(Profile::new(
                    next_value(&mut args)?.to_str().ok_or("invalid profile")?,
                )?);
            }
            Some("--approve-local-demo") if !approved => approved = true,
            Some("--case") if scenario.is_none() => {
                scenario = Some(
                    Scenario::parse(next_value(&mut args)?.to_str().ok_or("invalid case")?)
                        .ok_or("invalid case")?,
                );
            }
            Some("--max-ticks") if max_ticks.is_none() => {
                max_ticks = Some(
                    next_value(&mut args)?
                        .to_str()
                        .ok_or("invalid tick limit")?
                        .parse()
                        .map_err(|_| "invalid tick limit")?,
                );
            }
            Some("--retries") if retries.is_none() => {
                retries = Some(
                    next_value(&mut args)?
                        .to_str()
                        .ok_or("invalid retry limit")?
                        .parse()
                        .map_err(|_| "invalid retry limit")?,
                );
            }
            Some("--interactive") if !interactive => interactive = true,
            Some("--preview-ppm") if preview.is_none() => {
                preview = Some(PathBuf::from(next_value(&mut args)?))
            }
            _ => return Err("unknown or duplicate option"),
        }
    }
    if approved != (consent == Consent::SyntheticActions) {
        return Err("demo requires --approve-local-demo; observe must not include it");
    }
    Ok(Some(Args {
        profile: profile.ok_or("explicit --profile required")?,
        consent,
        scenario: scenario.unwrap_or(Scenario::Normal),
        limits: Limits::new(max_ticks.unwrap_or(16), retries.unwrap_or(2))?,
        interactive,
        preview,
    }))
}

fn show(tick: Tick) {
    println!(
        "tick={} observed={:?} action={:?} status={:?}",
        tick.ticks, tick.observation, tick.action, tick.status
    );
}

fn run(args: Args) -> Result<bool, &'static str> {
    let mut panel = SyntheticPanel::new(args.profile.clone(), args.scenario);
    let mut runner = Runner::start(&panel, args.profile.clone(), args.consent, args.limits)
        .map_err(|_| "scope mismatch")?;
    println!(
        "offline synthetic panel; profile={}; grant={:?}",
        args.profile.alias(),
        args.consent
    );
    if args.interactive {
        let stdin = io::stdin();
        let mut lines = stdin.lock().lines();
        println!("commands: step | pause | resume | cancel");
        while !runner.status().is_terminal() {
            print!("> ");
            io::stdout().flush().map_err(|_| "output failed")?;
            let Some(line) = lines.next() else {
                runner.cancel();
                break;
            };
            match line.map_err(|_| "input failed")?.trim() {
                "step" => show(runner.tick(&mut panel)),
                "pause" => {
                    runner.pause();
                    println!("{:?}", runner.status());
                }
                "resume" => {
                    runner.resume();
                    println!("{:?}", runner.status());
                }
                "cancel" => runner.cancel(),
                _ => println!("Use step, pause, resume or cancel."),
            }
        }
    } else {
        while !runner.status().is_terminal() {
            show(runner.tick(&mut panel));
        }
    }
    println!(
        "result={:?}; synthetic_actions={}",
        runner.status(),
        panel.action_count()
    );
    if let Some(path) = args.preview {
        // Never overwrite existing files (including links).
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| "could not create new preview file")?;
        file.write_all(&panel.preview().ppm())
            .map_err(|_| "preview write failed")?;
        println!("Saved local synthetic RGB preview.");
    }
    Ok(matches!(
        runner.status(),
        Status::Observed(_) | Status::Completed
    ))
}

fn main() -> ExitCode {
    match parse(std::env::args_os().skip(1)) {
        Ok(None) => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Some(args)) => match run(args) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}\n{HELP}");
            ExitCode::from(2)
        }
    }
}
