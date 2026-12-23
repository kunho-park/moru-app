//! What went wrong beside the work without stopping it. A terminal shows it;
//! an app without one says where it goes instead.

use std::fmt;
use std::sync::OnceLock;

type Keep = Box<dyn Fn(fmt::Arguments<'_>) + Send + Sync>;

static KEEP: OnceLock<Keep> = OnceLock::new();

/// From now on every note goes to `keep`. The first caller decides.
pub fn keep_with(keep: impl Fn(fmt::Arguments<'_>) + Send + Sync + 'static) {
    let _ = KEEP.set(Box::new(keep));
}

/// See [`warn!`](crate::warn).
pub fn note(words: fmt::Arguments<'_>) {
    match KEEP.get() {
        Some(keep) => keep(words),
        None => eprintln!("{words}"),
    }
}

/// Note what went wrong and goes on, in the words of [`format!`].
#[macro_export]
macro_rules! warn {
    ($($words:tt)*) => {
        $crate::notes::note(format_args!("warning: {}", format_args!($($words)*)))
    };
}
