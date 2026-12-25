//! Shared pieces of glue: configuration, the action grammar, the IPC
//! messages exchanged between gluewm, glue-panel and gluectl, and the small
//! process and logging helpers every binary needs.

pub mod action;
pub mod config;
pub mod config_edit;
pub mod ipc;
pub mod logging;
pub mod process;
pub mod rules;
pub mod wallpaper;

pub use action::{Action, Direction, SnapZone};
pub use config::Config;
