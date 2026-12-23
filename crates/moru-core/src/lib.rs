//! moru's translation core: scanning a modpack, reading and writing lang
//! files, protecting placeholders, batching, validation, the glossary and
//! translation memory, and the resource pack export. `golden/` holds frozen
//! expected results; [`golden::check_dir`] recomputes them.

pub mod archive;
pub mod batching;
pub mod cause;
pub mod entry;
mod font;
pub mod glossary;
pub mod golden;
pub mod handlers;
pub mod jar;
pub mod languages;
pub mod lines;
pub mod literal;
pub mod lock;
pub mod notes;
pub mod output;
pub mod pack_zip;
pub mod parsers;
pub mod placeholder;
pub mod quality;
pub mod raster;
pub mod scanner;
pub mod scene;
mod script;
mod structured;
pub mod text;
pub mod tm;
pub mod validator;
pub mod world;
