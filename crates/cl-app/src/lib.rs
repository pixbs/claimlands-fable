//! The application shell every platform boots into: winit window, GPU context, egui layer.
//! Platform entry points live in [`platform`].

mod app;
pub mod camera;
pub mod clocks;
pub mod dirty;
pub mod edits;
pub mod follow;
pub mod game;
pub mod glow;
pub mod lifecycle;
pub mod planet;
pub mod platform;
pub mod sample;
pub mod space;
mod time;
pub mod viewer;
pub mod world;

pub use app::App;
pub use camera::{Camera, Trackball};
pub use clocks::{Clocks, Drift, Stepper, Surf, Tick};
pub use dirty::{Build, Dirty};
pub use follow::Follow;
pub use game::{Action, Game, GameView, Order, Refusal, Selection, TerritoryView};
pub use glow::{Halo, Placement, placement};
pub use lifecycle::{Frame, Pacer, Transition};
pub use planet::{Layers, Planet, Shared};
pub use space::Backdrop;
pub use viewer::Viewer;
pub use world::{Rebuilt, World};

/// Build identifier shown in the readout.
pub const BUILD: &str = concat!("claimlands ", env!("CARGO_PKG_VERSION"));
