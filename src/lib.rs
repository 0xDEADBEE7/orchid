//! Provides the lib functionality.
pub mod agent;
pub mod client;
pub mod config;
pub mod hooks;
pub mod model;
pub mod provider;
pub mod store;
pub mod tools;
mod workspace;

pub use model::{Child, Event, EventKind, Metadata, Session, Status, TokenUsage};
pub use store::Store;
