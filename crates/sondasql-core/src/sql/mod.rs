//! SQL text handling: tokens for highlighting, splitting a script into
//! statements, running it, completing names, formatting it, and the
//! statements written for the user from the tree.

pub mod complete;
pub mod format;
pub mod run;
pub mod split;
pub mod templates;
pub mod tokens;
