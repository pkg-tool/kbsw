//! Local keyboard service, control socket and Linux setup.

#![deny(unsafe_code)]

pub mod cli;
mod correction;
pub mod dictionary;
pub mod ipc;
pub mod pipeline;
pub mod setup;
mod signals;
pub mod singleton;
pub mod sources;

pub use pipeline::{run, Dependencies, RunError};
