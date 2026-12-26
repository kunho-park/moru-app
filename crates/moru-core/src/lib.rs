//! moru's translation core: scanning a modpack, reading and writing lang
//! files, protecting placeholders, batching, validation, the glossary and
//! translation memory, and the resource pack export. `golden/` holds frozen
//! expected results; [`golden::check_dir`] recomputes them.
//!
//! What needs files, threads, SQLite or C is in the default feature
//! `native`. The rest is what a browser can do: put a shared translation
//! into a map ([`world::patch`]); and what the game mod counts with
//! ([`rows`]). Two more add what the mod does too: `code-text` finds the text
//! in the code of mods ([`jar::code_text`]), and `pictures` reads and writes
//! the PNG files of [`textures`].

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
#[cfg(feature = "code-text")]
pub mod jar;
#[cfg(feature = "native")]
pub mod languages;
pub mod lines;
pub mod literal;
pub mod lock;
pub mod mcmeta;
pub mod notes;
pub mod order;
#[cfg(feature = "native")]
pub mod output;
#[cfg(feature = "native")]
pub mod pack_zip;
mod parallel;
pub mod parsers;
pub mod placeholder;
mod progress;
#[cfg(feature = "native")]
pub mod quality;
pub mod rows;
#[cfg(feature = "native")]
pub mod scanner;
pub mod scene;
mod script;
mod structured;
pub mod text;
#[cfg(feature = "pictures")]
pub mod textures;
#[cfg(feature = "native")]
pub mod tm;
mod translated;
pub mod validator;
pub mod world;
