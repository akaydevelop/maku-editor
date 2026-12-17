//! UI foundation crate: design tokens, vector icons, branding, frosted modal backdrop, legacy
//! dropdown, and the automation element registry.
//!
//! Kept independent of `filmcraft-engine` and `craft-ui` so Maku's visual primitives compile in
//! parallel with the rest of the workspace and stay isolated from upstream `ui-egui` churn.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

pub mod automation;
pub mod backdrop;
pub mod brand;
pub mod icons;
pub mod legacy_dropdown;
pub mod theme;
