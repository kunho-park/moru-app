//! moru's translation core: scanning a modpack, reading and writing lang
//! files, protecting placeholders, batching, validation, the glossary and
//! translation memory, and the resource pack export. `golden/` holds frozen
//! expected results; [`golden::check_dir`] recomputes them.
//!
//! What needs files, threads, SQLite or C is in the default feature
//! `native`. The rest is what a browser can do: put a shared translation
//! into a map ([`world::patch`]).

// A map takes a part of most modules.
#![cfg_attr(not(feature = "native"), allow(dead_code))]

pub mod archive;
pub mod batching;
pub mod cause;
pub mod entry;
mod font;
pub mod glossary;
#[cfg(feature = "native")]
pub mod golden;
pub mod handlers;
#[cfg(feature = "native")]
pub mod jar;
pub mod literal;
pub mod lock;
#[cfg(feature = "native")]
pub mod output;
mod parallel;
pub mod parsers;
pub mod placeholder;
mod progress;
pub mod quality;
#[cfg(feature = "native")]
pub mod raster;
#[cfg(feature = "native")]
pub mod scanner;
pub mod scene;
mod structured;
pub mod text;
#[cfg(feature = "native")]
pub mod tm;
mod translated;
pub mod validator;
pub mod world;
