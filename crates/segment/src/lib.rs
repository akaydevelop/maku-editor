//! Promptable segmentation for the Roto Matte effect.
//!
//! - [`catalog`]: the SAM 2.1 Hiera-Tiny ONNX files (source URL pinned to a revision, SHA-256,
//!   size, licence) and where they live in the per-user data directory. Weights are **never**
//!   bundled or committed; the engine downloads them on request.
//! - [`prompts`]: turning painted strokes and a previous matte into SAM point prompts, and
//!   choosing among SAM's candidate masks.
//! - [`sam2`] (feature `sam2`): SAM 2.1 inference on ONNX Runtime, on the GPU through the WebGPU
//!   execution provider when one is available and on the CPU otherwise. Only the `maku-sam2`
//!   helper binary links it.
//! - [`protocol`] and [`client`]: the editor runs the model in that helper process and talks to
//!   it over pipes, so the editor never links ONNX Runtime (see [`protocol`] for why).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

pub mod catalog;
#[cfg(not(target_arch = "wasm32"))]
pub mod client;
pub mod prompts;
pub mod protocol;
#[cfg(feature = "sam2")]
pub mod sam2;

/// Side of the square image SAM 2.1 encodes.
pub const INPUT_SIDE: usize = 1024;
/// Side of the square low-resolution mask logits SAM 2.1 decodes.
pub const MASK_SIDE: usize = 256;

/// A point prompt in normalised image coordinates (`0..1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub label: Label,
}

/// What a point prompt says about the pixel under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    /// Part of the object.
    Foreground,
    /// Not part of the object.
    Background,
    /// The top-left corner of a box around the object.
    BoxTopLeft,
    /// The bottom-right corner of a box around the object.
    BoxBottomRight,
}

impl Label {
    /// The label value SAM's prompt encoder takes.
    pub fn code(self) -> i64 {
        match self {
            Label::Background => 0,
            Label::Foreground => 1,
            Label::BoxTopLeft => 2,
            Label::BoxBottomRight => 3,
        }
    }
}

/// One candidate mask: logits on a [`MASK_SIDE`]² grid covering the whole image, and the
/// model's own estimate of its quality.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub logits: Vec<f32>,
    pub score: f32,
}

/// Errors from loading or running a segmentation model.
#[derive(Debug, thiserror::Error)]
pub enum SegmentError {
    #[error("the SAM 2.1 model is not downloaded yet")]
    NotInstalled,
    #[error("{0}")]
    Runtime(String),
    #[error("the model returned an unexpected output: {0}")]
    Output(String),
}
