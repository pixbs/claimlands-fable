//! The application shell every platform boots into: winit window, GPU context, egui layer.
//! Platform entry points live in [`platform`].

mod app;
pub mod camera;
pub mod clocks;
pub mod glow;
pub mod planet;
pub mod platform;
pub mod space;
mod time;
pub mod world;

pub use app::App;
pub use camera::{Camera, Trackball};
pub use clocks::{Clocks, Drift, Stepper, Surf, Tick};
pub use glow::{Halo, Placement, placement};
pub use planet::{Layers, Planet, Shared};
pub use space::Backdrop;
pub use world::{Rebuild, World};

/// Build identifier shown in the readout.
pub const BUILD: &str = concat!("claimlands ", env!("CARGO_PKG_VERSION"));
