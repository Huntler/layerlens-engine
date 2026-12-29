//! # layerlens-simulate
//!
//! What the printer would really lay down: the same toolpath as [`layerlens_toolpath::Toolpaths`], but with the
//! machine's own faults on it — ringing from the frame's resonance, pressure lag at the corners, heat, sagging,
//! strings and warping — and the output is beads ([`layerlens_beads`]) again.
//!
//! The whole run is described by one [`SimConfig`](config::SimConfig): the printer's resonances and errors, the
//! material, and a switch and strength per effect. [`SimConfig`](config::SimConfig) reads and writes JSON, clamps
//! every number to a sensible range and reports what it had to change, so a hand-written or half-remembered config
//! still gives a picture. [`simulate`] runs it: the toolpath in, the beads out.
//!
//! Everything random is a hash of the seed and of the print's own quantities, never of the thread order: the same
//! print with the same config always gives the same beads. Pure CPU, no wgpu.
#![deny(missing_docs)]

mod channel;
mod collapse;
pub mod config;
mod cooling;
mod film;
mod flow;
mod ground;
mod heat;
mod lanes;
mod lay;
mod layer_lines;
mod lean;
pub mod materials;
mod melt;
mod nozzle;
pub mod params;
mod plan;
pub mod polymer;
mod process;
mod profiles;
mod ringing;
pub mod run;
mod strand;
mod stress;
mod strings;
mod surface;
mod thermal;
mod trouble;
mod warping;
mod watch;

pub use run::{Laying, simulate, simulate_live};

pub(crate) mod rng;

/// Errors that a simulation run can produce.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The print has no layers, so there is nothing to simulate.
    #[error("the print has no layers")]
    Empty,
    /// The run was cancelled through a [`Cancel`](layerlens_toolpath::Cancel) token.
    #[error("cancelled")]
    Cancelled,
    /// The print carries no motion log, which the simulation needs: parse it with the motion log on.
    #[error("the motion log is missing: parse the file with the motion log on")]
    NoMotion,
    /// The config could not be read.
    #[error("the config is not usable: {0}")]
    Config(String),
}
