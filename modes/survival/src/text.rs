//! Player-facing text. The mode never builds a display string: it names a key of
//! the bundle's strings (`bundles/survival/strings/en.ron`) and the numbers that fill
//! it, and the game formats it.

use mc_mode_sdk::mc_mode::{Text, TextArg};

/// Text with no arguments.
pub(crate) fn t(key: &str) -> Text {
    Text::key(key)
}

/// Text filled with whole numbers, `{0}`, `{1}`...
pub(crate) fn ints(key: &str, args: &[i64]) -> Text {
    Text {
        key: key.into(),
        args: args.iter().map(|a| TextArg::Int(*a)).collect(),
    }
}
