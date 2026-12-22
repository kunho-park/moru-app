//! Why a file could not be read or written. Windows answers in its own
//! language, so the causes a person can do something about get fixed words the
//! app translates; anything else keeps the system's.

use std::fmt::Display;
use std::io::{self, ErrorKind};

const IN_USE: &str = "in use by another program";

/// The cause alone.
pub fn cause(error: &io::Error) -> String {
    if error.get_ref().is_some() {
        let message = error.to_string();
        // A message of ours says what happened. One that wraps the system's,
        // as temporary files and archives do, still has its number.
        if !message.contains("(os error ") {
            return message;
        }
    }
    match error.kind() {
        ErrorKind::NotFound => "not found",
        ErrorKind::PermissionDenied => "access denied",
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "disk full",
        ErrorKind::ReadOnlyFilesystem => "read-only location",
        ErrorKind::InvalidFilename => "name too long or not allowed",
        ErrorKind::ResourceBusy | ErrorKind::ExecutableFileBusy => IN_USE,
        // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION have no kind.
        _ if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) => IN_USE,
        _ => return error.to_string(),
    }
    .to_owned()
}

/// The error with the file it is about.
pub fn at(path: impl Display, error: io::Error) -> io::Error {
    let path = path.to_string();
    // Windows resolves `C:\packs` to `\\?\C:\packs`, which nobody typed.
    let shown = match path.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => rest,
        _ => &path,
    };
    io::Error::new(error.kind(), format!("{shown}: {}", cause(&error)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_causes_read_the_same_in_every_system_language() {
        for (kind, words) in [
            (ErrorKind::NotFound, "not found"),
            (ErrorKind::PermissionDenied, "access denied"),
            (ErrorKind::StorageFull, "disk full"),
            (ErrorKind::ReadOnlyFilesystem, "read-only location"),
            (ErrorKind::InvalidFilename, "name too long or not allowed"),
            (ErrorKind::ResourceBusy, "in use by another program"),
        ] {
            assert_eq!(cause(&io::Error::from(kind)), words);
            assert_eq!(
                at("mods/a.jar", io::Error::from(kind)).to_string(),
                format!("mods/a.jar: {words}")
            );
        }
        let full = at(r"\\?\C:\packs", ErrorKind::StorageFull.into());
        assert_eq!(full.to_string(), r"C:\packs: disk full");
        let named = io::Error::new(ErrorKind::NotFound, "mods/a.jar has no member x");
        assert_eq!(cause(&named), "mods/a.jar has no member x");
        let missing = std::path::Path::new("no such folder");
        let wrapped = tempfile::tempdir_in(missing).unwrap_err();
        assert!(wrapped.get_ref().is_some());
        assert_eq!(cause(&wrapped), "not found");
    }

    #[test]
    fn a_real_missing_file_and_an_overlong_name_are_told_apart() {
        let folder = tempfile::tempdir().unwrap();
        let missing = std::fs::read(folder.path().join("a.json")).unwrap_err();
        assert_eq!(cause(&missing), "not found");
        let long = std::fs::write(folder.path().join("a".repeat(300)), "").unwrap_err();
        assert_eq!(cause(&long), "name too long or not allowed");
    }
}
