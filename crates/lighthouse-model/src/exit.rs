//! How a run ended, as the number a process exits with.

/// Nothing wrong was found.
pub const OK: u8 = 0;
/// Something was found: findings over the threshold, a failed test or
/// validation, stale docs, a contradiction.
pub const FOUND: u8 = 1;
/// The arguments or the environment were wrong.
pub const USAGE: u8 = 2;
/// The analysis did not finish, or could not decide.
pub const INCOMPLETE: u8 = 3;
