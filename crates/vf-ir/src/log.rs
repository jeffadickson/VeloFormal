use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

/// Global verbosity levels controlled by `-q` (`Quiet`), default (`Normal`), `-v` (`Verbose`),
/// `-vv` (`Debug`), or `VF_VERBOSE` / `VF_QUIET` environment variables.
/// All diagnostic/progress output goes to `stderr` so `stdout` (`--format json`, `dump-*`,
/// and final proof verdicts) remains clean and machine-parseable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Verbosity {
    Quiet = 0,
    Normal = 1,
    Verbose = 2,
    Debug = 3,
}

const UNSET: u8 = 255;
static LEVEL: AtomicU8 = AtomicU8::new(UNSET);
static START_TIME: OnceLock<Instant> = OnceLock::new();

fn init_start() -> Instant {
    *START_TIME.get_or_init(Instant::now)
}

fn env_default_level() -> u8 {
    if let Ok(v) = std::env::var("VF_QUIET") {
        let vl = v.trim().to_ascii_lowercase();
        if matches!(vl.as_str(), "1" | "true" | "yes" | "on") {
            return Verbosity::Quiet as u8;
        }
    }
    if let Ok(v) = std::env::var("VF_VERBOSE") {
        let vt = v.trim();
        if let Ok(n) = vt.parse::<u8>() {
            return match n {
                0 => Verbosity::Normal as u8,
                1 => Verbosity::Verbose as u8,
                _ => Verbosity::Debug as u8,
            };
        }
        let vl = vt.to_ascii_lowercase();
        if matches!(vl.as_str(), "true" | "yes" | "on") {
            return Verbosity::Verbose as u8;
        }
        if vl == "debug" || vl == "trace" {
            return Verbosity::Debug as u8;
        }
    }
    Verbosity::Normal as u8
}

/// Explicitly configure global verbosity (called by CLI argument parsing).
pub fn set_verbosity(v: Verbosity) {
    let _ = init_start();
    LEVEL.store(v as u8, Ordering::Relaxed);
}

/// Configure verbosity from CLI `-v` count and `-q` flag (falling back to `VF_VERBOSE`/`VF_QUIET`).
pub fn init_from_cli(verbose_count: u8, quiet: bool) {
    let _ = init_start();
    let v = if quiet {
        Verbosity::Quiet
    } else if verbose_count >= 2 {
        Verbosity::Debug
    } else if verbose_count == 1 {
        Verbosity::Verbose
    } else {
        match env_default_level() {
            0 => Verbosity::Quiet,
            2 => Verbosity::Verbose,
            3.. => Verbosity::Debug,
            _ => Verbosity::Normal,
        }
    };
    LEVEL.store(v as u8, Ordering::Relaxed);
}

#[inline]
pub fn level() -> Verbosity {
    let raw = LEVEL.load(Ordering::Relaxed);
    let eff = if raw == UNSET {
        let d = env_default_level();
        let _ = LEVEL.compare_exchange(UNSET, d, Ordering::Relaxed, Ordering::Relaxed);
        d
    } else {
        raw
    };
    match eff {
        0 => Verbosity::Quiet,
        1 => Verbosity::Normal,
        2 => Verbosity::Verbose,
        _ => Verbosity::Debug,
    }
}

#[inline]
pub fn is_quiet() -> bool {
    level() == Verbosity::Quiet
}

#[inline]
pub fn is_verbose() -> bool {
    level() >= Verbosity::Verbose
}

#[inline]
pub fn is_debug() -> bool {
    level() >= Verbosity::Debug
}

pub fn elapsed_secs() -> f64 {
    init_start().elapsed().as_secs_f64()
}

/// Emit an informational notice to `stderr` unless `-q` (`Quiet`) is active.
pub fn info(msg: fmt::Arguments<'_>) {
    if !is_quiet() {
        eprintln!("{msg}");
    }
}

/// Emit a timestamped progress message to `stderr` when `-v` or `-vv` is active.
pub fn verbose(tag: &str, msg: fmt::Arguments<'_>) {
    if is_verbose() {
        eprintln!("[+{:7.3}s] [{tag}] {msg}", elapsed_secs());
    }
}

/// Emit a timestamped deep diagnostic message to `stderr` when `-vv` is active.
pub fn debug(tag: &str, msg: fmt::Arguments<'_>) {
    if is_debug() {
        eprintln!("[+{:7.3}s] [{tag}] {msg}", elapsed_secs());
    }
}
