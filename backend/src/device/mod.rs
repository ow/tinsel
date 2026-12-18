pub mod client;
pub mod discovery;
pub mod lifx;
pub mod rt;

#[cfg(test)]
pub use client::Point;
pub use client::{Client, Gestalt, Layout};
pub use discovery::discover_default;
