//! A host for After Effects-format effect plug-ins (`.aex`), for personal use with FilmCraft.
//! It presents itself as Premiere (`appl_id` `PrMr`), the way Premiere hosts AE effects.
#![allow(clippy::missing_safety_doc)]

mod ansi;
pub mod host;
pub mod pipl;
mod stubs;
mod suites;
