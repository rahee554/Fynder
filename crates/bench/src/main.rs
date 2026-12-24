//! Benchmark harness for the index engine (docs/QUALITY.md). It reports only what it measured.
//! Usage and the meaning of the numbers: benchmarks/README.md.
mod measure;
mod synth;
mod sys;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage:
  bench synth --records 100000,1000000 [--out file.json] [--seed N] [--runs 200] [--warmup 20]
              [--bursts 200] [--key-ms 20] [--batches 100] [--idle-secs 20] [--allow-debug]
  bench scan --records 1000000,4000000 [--out file.json] [--seed N]
  bench real";

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub records: Vec<u64>,
    pub out: Option<PathBuf>,
    pub seed: u64,
    pub runs: usize,
    pub warmup: usize,
    pub bursts: usize,
    pub key_ms: u64,
    pub batches: usize,
    pub idle_secs: u64,
    pub allow_debug: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            records: Vec::new(),
            out: None,
            seed: 1,
            runs: 200,
            warmup: 20,
            bursts: 200,
            key_ms: 20,
            batches: 100,
            idle_secs: 20,
            allow_debug: false,
        }
    }
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut args = args.iter();
    let number = |s: &str| s.parse::<u64>().map_err(|_| format!("not a number: {s}"));
    while let Some(flag) = args.next() {
        if flag == "--allow-debug" {
            o.allow_debug = true;
            continue;
        }
        let v = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--records" => o.records = v.split(',').map(number).collect::<Result<_, _>>()?,
            "--out" => o.out = Some(v.into()),
            "--seed" => o.seed = number(v)?,
            "--runs" => o.runs = number(v)? as usize,
            "--warmup" => o.warmup = number(v)? as usize,
            "--bursts" => o.bursts = number(v)? as usize,
            "--key-ms" => o.key_ms = number(v)?,
            "--batches" => o.batches = number(v)? as usize,
            "--idle-secs" => o.idle_secs = number(v)?,
            _ => return Err(format!("unknown option: {flag}")),
        }
    }
    if o.records.is_empty() || o.records.iter().any(|&n| !(1_000..=50_000_000).contains(&n)) {
        return Err("--records needs sizes between 1000 and 50000000".into());
    }
    if o.runs == 0 || o.bursts == 0 || o.batches == 0 || o.idle_secs == 0 {
        return Err("--runs, --bursts, --batches and --idle-secs must be above zero".into());
    }
    Ok(o)
}

/// Index files of one benchmark run; removed on drop, so also after an error.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<TempDir> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let p = std::env::temp_dir().join(format!("fynder-bench-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&p)?;
        Ok(TempDir(p))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("could not remove {}: {e}", self.0.display());
        }
    }
}

/// Runs one phase in a fresh process, so that its memory numbers are its own.
fn child(phase: &str, records: u64, dir: &Path, args: &[String]) -> Result<Value, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = dir.join(format!("{phase}.json"));
    let status = Command::new(exe)
        .args(["child", phase, &records.to_string()])
        .args([dir.join("index"), out.clone()])
        .args(args)
        .status()
        .map_err(|e| format!("cannot start the {phase} phase: {e}"))?;
    if !status.success() {
        return Err(format!("the {phase} phase for {records} records failed: {status}"));
    }
    let text = std::fs::read(out).map_err(|e| e.to_string())?;
    serde_json::from_slice(&text).map_err(|e| e.to_string())
}

/// A full build, then a restart that reads the drive again with nothing and with 1 % changed. Each
/// step is a process of its own.
fn scan(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    if cfg!(debug_assertions) && !o.allow_debug {
        return Err("this is a debug build; use --release, or --allow-debug".into());
    }
    let mut out = Vec::new();
    for &records in &o.records {
        let dir = TempDir::new().map_err(|e| format!("temp folder: {e}"))?;
        for phase in ["build", "same", "changed"] {
            out.push(json!({ "phase": phase, "result": child(phase, records, &dir.0, args)? }));
        }
    }
    let Some(path) = o.out else { return Ok(()) };
    let report = json!({ "data": "synthetic", "environment": sys::environment(), "scans": out });
    let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn synth(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    let debug = cfg!(debug_assertions);
    if debug && o.out.is_some() && !o.allow_debug {
        return Err("this is a debug build; use --release, or --allow-debug to mark the file".into());
    }
    let environment = sys::environment();
    println!("{}", serde_json::to_string_pretty(&environment).unwrap_or_default());
    if debug {
        println!("DEBUG BUILD: these numbers say nothing about performance");
    }
    let mut sizes = Vec::new();
    for &records in &o.records {
        let dir = TempDir::new().map_err(|e| format!("temp folder: {e}"))?;
        let before = sys::compilers_running();
        println!("\n== {records} records ==");
        let index = child("index", records, &dir.0, args)?;
        let serve = child("serve", records, &dir.0, args)?;
        let after = sys::compilers_running();
        let quiet = before.as_ref().is_some_and(Vec::is_empty) && after.as_ref().is_some_and(Vec::is_empty);
        if !quiet {
            println!("NOT FINAL: compilers were running or could not be listed: {before:?} {after:?}");
        }
        sizes.push(json!({
            "records_requested": records,
            "compilers_before": before,
            "compilers_after": after,
            "noisy": !quiet,
            "index": index,
            "serve": serve,
        }));
    }
    let Some(path) = o.out else { return Ok(()) };
    let report = json!({
        "data": "synthetic",
        "debug_build": debug,
        "environment": environment,
        "seed": o.seed,
        "runs_per_case": o.runs,
        "warmup_runs": o.warmup,
        "bursts": o.bursts,
        "key_interval_ms": o.key_ms,
        "churn_batches": o.batches,
        "idle_window_s": o.idle_secs,
        "sizes": sizes,
    });
    let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("\nwrote {}", path.display());
    Ok(())
}

/// `child <phase> <records> <index folder> <result file> <options of the parent>`
fn run_child(args: &[String]) -> Result<(), String> {
    let [phase, records, dir, out, rest @ ..] = args else { return Err("child: arguments".into()) };
    let records = records.parse().map_err(|_| "child: records".to_string())?;
    let o = parse(rest)?;
    let result = match phase.as_str() {
        "index" => measure::index(records, Path::new(dir), &o)?,
        "serve" => measure::serve(records, Path::new(dir), &o)?,
        "build" | "same" => measure::scan(records, 0, Path::new(dir), &o)?,
        "changed" => measure::scan(records, 10, Path::new(dir), &o)?,
        _ => return Err("child: phase".into()),
    };
    std::fs::write(out, result.to_string()).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("synth") => synth(&args[1..]),
        Some("scan") => scan(&args[1..]),
        Some("child") => run_child(&args[1..]),
        Some("real") => {
            eprintln!("bench real: not implemented. It needs the drive provider from SF-06.");
            return ExitCode::from(2);
        }
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
