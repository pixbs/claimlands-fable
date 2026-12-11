//! The application shell every platform boots into: winit window, GPU context, egui layer.
//! Platform entry points live in [`platform`].

mod app;
pub mod camera;
pub mod clocks;
pub mod glow;
pub mod planet;
pub mod platform;
pub mod sample;
pub mod space;
mod time;
pub mod viewer;

pub use app::App;
pub use camera::{Camera, Trackball};
pub use clocks::{Clocks, Drift, Stepper, Surf, Tick};
pub use glow::{Halo, Placement, placement};
pub use planet::Planet;
pub use space::Backdrop;
pub use viewer::Viewer;

/// Build identifier shown in the readout.
pub const BUILD: &str = concat!("claimlands ", env!("CARGO_PKG_VERSION"));
