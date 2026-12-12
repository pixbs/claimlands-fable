//! The application shell every platform boots into: winit window, GPU context, egui layer.
//! Platform entry points live in [`platform`].

mod app;
pub mod camera;
mod clipboard;
pub mod clocks;
pub mod dirty;
pub mod edits;
pub mod follow;
pub mod game;
pub mod glow;
pub mod lifecycle;
pub mod motion;
pub mod planet;
pub mod platform;
pub mod progress;
pub mod sample;
pub mod save;
pub mod space;
mod start;
#[cfg(test)]
mod test_levels;
#[cfg(test)]
mod test_log;
mod time;
pub mod victory;
pub mod viewer;
pub mod world;

pub use app::App;
pub use camera::{Camera, Trackball};
pub use clocks::{Clocks, Drift, Stepper, Surf, Tick};
pub use dirty::{Build, Dirty};
pub use follow::{Follow, Window};
pub use glow::{Halo, Placement, placement};
pub use lifecycle::{Frame, Pacer, Transition};
pub use motion::{Motion, Shown, Spot};
pub use planet::{Layers, Planet, Shared, StarPose};
pub use space::Backdrop;
pub use viewer::Viewer;
pub use world::{Rebuilt, World};

/// Build identifier shown in the readout.
pub const BUILD: &str = concat!("claimlands ", env!("CARGO_PKG_VERSION"));
