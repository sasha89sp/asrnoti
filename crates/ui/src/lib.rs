slint::include_modules!();

/// Single source of truth for version history embedded into the native binary at compile time.
pub const EMBEDDED_CHANGELOG: &str = include_str!("../../../CHANGELOG.md");
