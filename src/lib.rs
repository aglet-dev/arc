//! Core library of `arc`. The CLI is a thin layer over these modules.

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
compile_error!("arc runs on Linux and macOS only");

pub mod client;
pub mod config;
pub mod deploy;
pub mod files;
pub mod model;
pub mod proto;
pub mod remote_env;
pub mod request;
pub mod runner;
pub mod survival;
pub mod transport;
