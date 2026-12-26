//! What a mod jar says about itself beyond its language files: the text in its
//! code, the CurseForge fingerprint of its bytes, and the CurseForge project
//! launchers recorded for it.

mod class_file;
pub mod code_text;
#[cfg(feature = "native")]
pub mod fingerprint;
#[cfg(feature = "native")]
pub mod launcher;

pub use code_text::{CodeMod, CodeText, TextUse};
#[cfg(feature = "native")]
pub use fingerprint::{curseforge_fingerprint, curseforge_fingerprint_of, curseforge_fingerprints};
#[cfg(feature = "native")]
pub use launcher::{LauncherIdentity, LauncherSource, launcher_identities};
