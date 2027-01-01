//! Deploys a profile's publication to a remote dedicated server.
//!
//! Launching a server on this machine lives in [`server`](super::server),
//! which also stores the settings and credentials of both.

pub mod commands;

pub(crate) mod client_only;
pub(crate) mod engine;
pub(crate) mod host;
pub(crate) mod operation;
pub(crate) mod paths;
pub(crate) mod plan;
pub(crate) mod progress;
pub(crate) mod remote;
pub(crate) mod remote_sync;
pub(crate) mod service;
pub(crate) mod settings;
pub(crate) mod spec;
pub(crate) mod stage;
pub(crate) mod state;
