//! Narrow Windows desktop boundary. Only guarded transient work-area changes, no registry or service changes.
#![deny(unsafe_op_in_unsafe_fn)]
#[cfg(any(windows, test))]
mod edges;
#[cfg(windows)]
mod native;
#[cfg(any(windows, test, feature = "protocol-tests"))]
mod policy;
#[cfg(any(windows, test))]
mod topology;
#[cfg(any(windows, test))]
mod workarea;
#[cfg(windows)]
pub use native::*;

#[cfg(all(windows, feature = "events"))]
mod events;
#[cfg(all(windows, feature = "events"))]
pub use events::{WindowEvents, WINDOWS_CHANGED};

#[cfg(all(windows, feature = "events"))]
mod pins;
#[cfg(all(windows, feature = "events"))]
pub use pins::{launch_pinned, verified_local_exe};

#[cfg(windows)]
mod glass;
pub mod pixels;
#[cfg(windows)]
pub use glass::{configure_glass, GlassKind, GlassMode};

#[cfg(any(windows, test, feature = "protocol-tests"))]
#[doc(hidden)]
pub mod guard_protocol;
