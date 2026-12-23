//! Shared pieces of glue: configuration, the action grammar and the IPC
//! messages exchanged between gluewm, glue-panel and gluectl.

pub mod action;
pub mod config;
pub mod ipc;

pub use action::{Action, Direction, SnapZone};
pub use config::Config;
