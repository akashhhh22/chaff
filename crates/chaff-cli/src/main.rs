//! Zero-dependency CLI for Chaff ("Separate your memories from the chaff").

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use chaff_core::{
    ChaffConfig, ConfidenceScore, ExecutionMode, FaceDetector, HeuristicFaceDetector,
    LocalFsExecutor, NoopFaceDetector, execute_plan, scan_and_plan, undo_run,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP_TEXT: &str = "\
Chaff — Separate your memories from the chaff (100% offline photo & meme cleaner)

USAGE:
  chaff scan <dir> [OPTIONS]
  chaff clean <dir> [OPTIONS]
  chaff undo <dir> <run-id> [--json]
  chaff --help | --version

COMMANDS:
  scan <dir>              Analyze gallery in DryRun mode (zero disk changes)
  clean <dir>             Execute gallery cleanup (defaults to reversible --mode stage)
  undo <dir> <run-id>     Restore all files staged during <run-id>

OPTIONS:
  --mode <stage|purge>        Cleanup mode for `clean` [default: stage]
  --memes-only                Target only auto-detected memes (Face Shield still enforced)
  --diet                      Enable Ghost Diet atomic shrink-in-place (>=25% savings gate)
  --meme-threshold <0-100>    Minimum MemeScore threshold [default: 70]
  --screenshot-ttl <hours>    Screenshot expiration TTL in hours [default: 24]
  --no-face-shield            Disable Face Shield portrait lock
  --json                      Emit machine-readable JSON output
  -h, --help                  Print help information
  -V, --version               Print version information
";

#[derive(Debug)]
enum CommandSpec {
    Help,
    Version,
    Scan {
        dir: PathBuf,
        opts: ScanCleanOpts,
    },
    Clean {
        dir: PathBuf,
        mode: ExecutionMode,
        opts: ScanCleanOpts,
    },
    Undo {
        dir: PathBuf,
        run_id: String,
        json: bool,
    },
}

#[derive(Debug, Clone, Default)]
struct ScanCleanOpts {
    json: bool,
    memes_only: bool,
    diet: bool,
    no_face_shield: bool,
    meme_threshold: Option<ConfidenceScore>,
    screenshot_ttl_hours: Option<u64>,
}

fn parse_args<I>(args: I) -> Result<CommandSpec, String>
where
    I: IntoIterator<Item = String>,
{
    let tokens: Vec<String> = args.into_iter().collect();
    if tokens.is_empty() {
        return Ok(CommandSpec::Help);
    }

    match tokens[0].as_str() {
        "-h" | "--help" | "help" => Ok(CommandSpec::Help),
        "-V" | "--version" | "version" => Ok(CommandSpec::Version),
        "scan" => parse_scan_or_clean(&tokens[1..], false),
        "clean" => parse_scan_or_clean(&tokens[1..], true),
        "undo" => parse_undo(&tokens[1..]),
        other => Err(format!("unknown command or option '{other}'. Run `chaff --help`.")),
    }
}

fn parse_u8_score(raw: &str) -> Result<ConfidenceScore, String> {
    let val: u8 = raw
        .parse()
        .map_err(|_| format!("invalid --meme-threshold '{raw}': expected integer 0..=100"))?;
    ConfidenceScore::try_new(val)
        .map_err(|_| format!("invalid --meme-threshold '{raw}': expected integer 0..=100"))
}

fn parse_mode(raw: &str) -> Result<ExecutionMode, String> {
    match raw.to_ascii_lowercase().as_str() {
        "stage" => Ok(ExecutionMode::StageToTrash),
        "purge" => Ok(ExecutionMode::AutoPurge),
        _ => Err(format!(
            "invalid --mode '{raw}': expected 'stage' or 'purge'"
        )),
    }
}

fn parse_scan_or_clean(tokens: &[String], is_clean: bool) -> Result<CommandSpec, String> {
    let mut dir: Option<PathBuf> = None;
    let mut opts = ScanCleanOpts::default();
    let mut mode = ExecutionMode::StageToTrash;

    let mut idx = 0usize;
    while idx < tokens.len() {
        let arg = tokens[idx].as_str();
        match arg {
            "-h" | "--help" => return Ok(CommandSpec::Help),
            "--json" => opts.json = true,
            "--memes-only" => opts.memes_only = true,
            "--diet" => opts.diet = true,
            "--no-face-shield" => opts.no_face_shield = true,
            "--meme-threshold" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "missing value for --meme-threshold <0-100>".to_owned())?;
                opts.meme_threshold = Some(parse_u8_score(val)?);
            }
            "--screenshot-ttl" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "missing value for --screenshot-ttl <hours>".to_owned())?;
                let hours: u64 = val.parse().map_err(|_| {
                    format!("invalid --screenshot-ttl '{val}': expected non-negative hours")
                })?;
                opts.screenshot_ttl_hours = Some(hours);
            }
            "--mode" if is_clean => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "missing value for --mode <stage|purge>".to_owned())?;
                mode = parse_mode(val)?;
            }
            _ if arg.starts_with("--meme-threshold=") => {
                let (_, val) = arg.split_once('=').unwrap();
                opts.meme_threshold = Some(parse_u8_score(val)?);
            }
            _ if arg.starts_with("--screenshot-ttl=") => {
                let (_, val) = arg.split_once('=').unwrap();
                let hours: u64 = val.parse().map_err(|_| {
                    format!("invalid --screenshot-ttl '{val}': expected non-negative hours")
                })?;
                opts.screenshot_ttl_hours = Some(hours);
            }
            _ if is_clean && arg.starts_with("--mode=") => {
                let (_, val) = arg.split_once('=').unwrap();
                mode = parse_mode(val)?;
            }
            _ if arg.starts_with('-') => {
                return Err(format!("unknown option '{arg}'"));
            }
            _ => {
                if dir.is_some() {
                    return Err(format!("unexpected extra positional argument '{arg}'"));
                }
                dir = Some(PathBuf::from(arg));
            }
        }
        idx += 1;
    }

    let target_dir = dir.ok_or_else(|| {
        if is_clean {
            "missing required <dir> argument for `chaff clean <dir>`".to_owned()
        } else {
            "missing required <dir> argument for `chaff scan <dir>`".to_owned()
        }
    })?;

    if is_clean {
        Ok(CommandSpec::Clean {
            dir: target_dir,
            mode,
            opts,
        })
    } else {
        Ok(CommandSpec::Scan {
            dir: target_dir,
            opts,
        })
    }
}

fn parse_undo(tokens: &[String]) -> Result<CommandSpec, String> {
    let mut dir: Option<PathBuf> = None;
    let mut run_id: Option<String> = None;
    let mut json = false;

    for token in tokens {
        match token.as_str() {
            "-h" | "--help" => return Ok(CommandSpec::Help),
            "--json" => json = true,
            _ if token.starts_with('-') => return Err(format!("unknown option '{token}'")),
            _ => {
                if dir.is_none() {
                    dir = Some(PathBuf::from(token));
                } else if run_id.is_none() {
                    run_id = Some(token.clone());
                } else {
                    return Err(format!("unexpected extra argument '{token}'"));
                }
            }
        }
    }

    let dir = dir.ok_or_else(|| "missing <dir> for `chaff undo <dir> <run-id>`".to_owned())?;
    let run_id =
        run_id.ok_or_else(|| "missing <run-id> for `chaff undo <dir> <run-id>`".to_owned())?;

    Ok(CommandSpec::Undo { dir, run_id, json })
}

fn build_config(opts: &ScanCleanOpts, mode: ExecutionMode) -> ChaffConfig {
    let mut config = ChaffConfig {
        memes_only: opts.memes_only,
        enable_ghost_diet: opts.diet,
        face_shield_enabled: !opts.no_face_shield,
        meme_auto_purge: mode == ExecutionMode::AutoPurge,
        ..ChaffConfig::default()
    };
    if let Some(threshold) = opts.meme_threshold {
        config.meme_threshold = threshold;
        config.meme_score_threshold = threshold;
    }
    if let Some(ttl_hours) = opts.screenshot_ttl_hours {
        config.screenshot_ttl_hours = ttl_hours;
        config.screenshot_ttl_secs = ttl_hours.saturating_mul(3_600);
    }
    config
}

fn format_mb(bytes: u64) -> String {
    format!("{:.2} MB", (bytes as f64) / 1_048_576.0)
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn execute_scan_or_clean(
    dir: &Path,
    mode: ExecutionMode,
    opts: &ScanCleanOpts,
    is_clean: bool,
    out: &mut dyn Write,
) -> Result<(), String> {
    let now_secs = current_epoch_secs();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let run_id = format!("run-{now_secs}-{}-{nanos}", std::process::id());

    let config = build_config(opts, mode);
    let heuristic = HeuristicFaceDetector;
    let noop = NoopFaceDetector;
    let detector: &dyn FaceDetector = if config.face_shield_enabled {
        &heuristic
    } else {
        &noop
    };

    let scan_res = scan_and_plan(dir, &config, detector, now_secs, &run_id)
        .map_err(|e| format!("scan error: {e}"))?;
    let executor = LocalFsExecutor::new(dir, config);
    let exec_rep = execute_plan(&scan_res.plan, &scan_res.items, mode, &executor)
        .map_err(|e| format!("execution error: {e}"))?;

    let undo_cmd = if mode == ExecutionMode::StageToTrash && exec_rep.trashed_count > 0 {
        Some(format!("chaff undo \"{}\" {}", dir.display(), exec_rep.run_id))
    } else {
        None
    };

    if opts.json {
        let payload = serde_json::json!({
            "command": if is_clean { "clean" } else { "scan" },
            "directory": dir,
            "scan_report": scan_res.report,
            "execution_report": exec_rep,
            "undo_command": undo_cmd,
            "warnings": scan_res.warnings,
        });
        let rendered = serde_json::to_string_pretty(&payload)
            .map_err(|e| format!("JSON output error: {e}"))?;
        writeln!(out, "{rendered}").map_err(|e| e.to_string())?;
        return Ok(());
    }

    let r = &scan_res.report;
    let header = if is_clean {
        format!("Chaff Clean ({mode:?})")
    } else {
        "Chaff Scan (DryRun)".to_owned()
    };
    writeln!(out, "=== {header} ===").map_err(|e| e.to_string())?;
    writeln!(out, "Directory          : {}", dir.display()).map_err(|e| e.to_string())?;
    writeln!(out, "Scanned files      : {}", r.scanned_files).map_err(|e| e.to_string())?;
    writeln!(
        out,
        "Protected memories : {} (Face Shield: {})",
        r.protected_items, r.face_shielded_items
    )
    .map_err(|e| e.to_string())?;
    writeln!(out, "  Exact duplicates : {}", r.exact_duplicates).map_err(|e| e.to_string())?;
    writeln!(out, "  Near duplicates  : {}", r.near_duplicates).map_err(|e| e.to_string())?;
    writeln!(out, "  Burst rejects    : {}", r.burst_rejects).map_err(|e| e.to_string())?;
    writeln!(out, "  Memes            : {}", r.memes).map_err(|e| e.to_string())?;
    writeln!(
        out,
        "  Defects          : {} (dark: {}, blown: {}, blurry: {})",
        r.pocket_dark + r.overexposed + r.blurry,
        r.pocket_dark,
        r.overexposed,
        r.blurry
    )
    .map_err(|e| e.to_string())?;
    writeln!(out, "  Expired screens  : {}", r.expired_screenshots).map_err(|e| e.to_string())?;
    writeln!(out, "  Ghost Diet       : {}", r.ghost_diet_candidates).map_err(|e| e.to_string())?;
    writeln!(
        out,
        "Space {}   : {} ({} bytes)",
        if is_clean { "reclaimed " } else { "reclaimable" },
        format_mb(exec_rep.bytes_reclaimed),
        exec_rep.bytes_reclaimed
    )
    .map_err(|e| e.to_string())?;
    writeln!(out, "Warnings           : {}", r.warnings_count).map_err(|e| e.to_string())?;

    if let Some(cmd) = undo_cmd {
        writeln!(out, "Run ID             : {}", exec_rep.run_id).map_err(|e| e.to_string())?;
        writeln!(out, "Undo command       : {cmd}").map_err(|e| e.to_string())?;
    }

    Ok(())
}

fn run_cli<I>(args: I, out: &mut dyn Write) -> Result<(), (u8, String)>
where
    I: IntoIterator<Item = String>,
{
    let spec = parse_args(args).map_err(|msg| (2u8, msg))?;
    match spec {
        CommandSpec::Help => {
            write!(out, "{HELP_TEXT}").map_err(|e| (1u8, e.to_string()))?;
            Ok(())
        }
        CommandSpec::Version => {
            writeln!(out, "chaff {VERSION}").map_err(|e| (1u8, e.to_string()))?;
            Ok(())
        }
        CommandSpec::Scan { dir, opts } => {
            execute_scan_or_clean(&dir, ExecutionMode::DryRun, &opts, false, out)
                .map_err(|msg| (1u8, msg))
        }
        CommandSpec::Clean { dir, mode, opts } => {
            execute_scan_or_clean(&dir, mode, &opts, true, out).map_err(|msg| (1u8, msg))
        }
        CommandSpec::Undo { dir, run_id, json } => {
            let report = undo_run(&dir, &run_id).map_err(|e| (1u8, format!("undo error: {e}")))?;
            if json {
                let payload = serde_json::json!({
                    "command": "undo",
                    "directory": dir,
                    "undo_report": report,
                });
                let rendered = serde_json::to_string_pretty(&payload)
                    .map_err(|e| (1u8, format!("JSON output error: {e}")))?;
                writeln!(out, "{rendered}").map_err(|e| (1u8, e.to_string()))?;
            } else {
                writeln!(
                    out,
                    "Restored {} file(s) ({}) from run '{}'.",
                    report.restored_count,
                    format_mb(report.restored_bytes),
                    report.run_id
                )
                .map_err(|e| (1u8, e.to_string()))?;
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let mut stdout = io::stdout().lock();
    match run_cli(std::env::args().skip(1), &mut stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            let _ = writeln!(io::stderr().lock(), "error: {msg}");
            ExitCode::from(code)
        }
    }
}
