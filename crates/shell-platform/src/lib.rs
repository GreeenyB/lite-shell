//! Narrow Windows desktop boundary. No persistent SPI, registry or service changes.
#![deny(unsafe_op_in_unsafe_fn)]
#[cfg(any(windows, test))]
mod edges;
#[cfg(windows)]
mod native;
#[cfg(any(windows, test))]
mod policy;
#[cfg(any(windows, test))]
mod topology;
#[cfg(windows)]
pub use native::*;

#[cfg(all(windows, feature = "events"))]
mod events;
#[cfg(all(windows, feature = "events"))]
pub use events::{WindowEvents, WINDOWS_CHANGED};

#[cfg(all(windows, feature = "events"))]
mod pins;
#[cfg(all(windows, feature = "events"))]
pub use pins::launch_pinned;

#[cfg(windows)]
mod glass;
pub mod pixels;
#[cfg(windows)]
pub use glass::{configure_glass, GlassKind, GlassMode};
