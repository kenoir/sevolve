//! Status messages on stderr: `info!` for normal messages, `progress!` for a self-updating
//! line (only when stderr is a terminal), and `verbose!` for detail enabled by `--verbose`.

use std::fmt::Arguments;
use std::io::{IsTerminal, Write, stderr};
use std::sync::atomic::{AtomicBool, Ordering};

static QUIET: AtomicBool = AtomicBool::new(false);
static VERBOSE: AtomicBool = AtomicBool::new(false);
/// Whether a progress line is on screen and must be cleared before the next message.
static PROGRESS_SHOWN: AtomicBool = AtomicBool::new(false);

pub fn configure(quiet: bool, verbose: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
    VERBOSE.store(verbose && !quiet, Ordering::Relaxed);
}

pub fn is_verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

fn clear_progress(err: &mut impl Write) {
    if PROGRESS_SHOWN.swap(false, Ordering::Relaxed) {
        let _ = write!(err, "\r\x1b[2K");
    }
}

pub fn info(args: Arguments) {
    if QUIET.load(Ordering::Relaxed) {
        return;
    }
    let mut err = stderr().lock();
    clear_progress(&mut err);
    let _ = writeln!(err, "sevolve: {args}");
}

/// Always printed, even with `--quiet`.
pub fn error(args: Arguments) {
    let mut err = stderr().lock();
    clear_progress(&mut err);
    let _ = writeln!(err, "sevolve: error: {args}");
}

pub fn progress(args: Arguments) {
    if QUIET.load(Ordering::Relaxed) || !stderr().is_terminal() {
        return;
    }
    let mut err = stderr().lock();
    let _ = write!(err, "\r\x1b[2Ksevolve: {args}");
    let _ = err.flush();
    PROGRESS_SHOWN.store(true, Ordering::Relaxed);
}

/// End the progress line, if one is showing.
pub fn progress_done() {
    clear_progress(&mut stderr().lock());
}

#[macro_export]
macro_rules! info {
    ($($t:tt)*) => { $crate::report::info(format_args!($($t)*)) };
}

#[macro_export]
macro_rules! error {
    ($($t:tt)*) => { $crate::report::error(format_args!($($t)*)) };
}

#[macro_export]
macro_rules! progress {
    ($($t:tt)*) => { $crate::report::progress(format_args!($($t)*)) };
}

#[macro_export]
macro_rules! verbose {
    ($($t:tt)*) => {
        if $crate::report::is_verbose() {
            $crate::report::info(format_args!($($t)*))
        }
    };
}
