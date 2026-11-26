//! What a mod jar says about itself beyond its language files: display text
//! compiled into its classes, the CurseForge fingerprint of its bytes, and
//! the CurseForge project launchers recorded for it.

pub mod class_file;
pub mod fingerprint;
pub mod hardcoded;
pub mod launcher;

pub use fingerprint::{curseforge_fingerprint, curseforge_fingerprint_of, curseforge_fingerprints};
pub use hardcoded::{
    HardcodedKind, HardcodedMod, HardcodedString, HardcodedVerdict, MAX_STRINGS_PER_MOD,
    find_hardcoded,
};
pub use launcher::{LauncherIdentity, LauncherSource, launcher_identities};
