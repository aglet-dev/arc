//! Core library of `arc`. The CLI is a thin layer over these modules.

//!
//! On Windows there is only the side on the other machine, so the modules of the
//! client are missing there.

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("arc runs on Linux, macOS and Windows only");

#[cfg(unix)]
pub mod caller;
#[cfg(unix)]
pub mod client;
#[cfg(unix)]
pub mod config;
#[cfg(unix)]
pub mod deploy;
pub mod files;
#[cfg(unix)]
pub mod forward;
pub mod installed;
pub mod jobs;
pub mod model;
#[cfg(unix)]
pub mod names;
pub mod proto;
pub mod remote_env;
pub mod request;
pub mod runner;
pub mod script;
pub mod survival;
pub mod sync;
#[cfg(unix)]
pub mod transport;
pub mod tree;
#[cfg(windows)]
mod windows;
