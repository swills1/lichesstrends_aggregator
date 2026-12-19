use std::sync::atomic::{AtomicBool, Ordering};

static VERBOSE: AtomicBool = AtomicBool::new(false);

pub fn set(enabled: bool) {
    VERBOSE.store(enabled, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

// Exported at the crate root so the CLI can call it as `lta::vprintln!`.
// `$crate` makes it work from outside the library; the `#[macro_use]` on
// `mod verbose` in lib.rs makes it visible to the other modules.
#[macro_export]
macro_rules! vprintln {
    ($($arg:tt)*) => {{
        if $crate::verbose::enabled() {
            eprintln!($($arg)*);
        }
    }}
}