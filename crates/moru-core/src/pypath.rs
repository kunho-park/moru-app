//! `pathlib.PurePosixPath` and `os.path` string semantics.
//!
//! The engine keys files by their path *strings* (`str(path)`), lowercases
//! and pattern-matches them, and joins paths with `/`, which normalizes
//! them. These helpers give the same strings the Python scanner and
//! generator produce on POSIX.

/// `str(PurePosixPath(path))`: empty and `.` components dropped, repeated
/// slashes collapsed (exactly two leading slashes are kept), no trailing
/// slash; `""` becomes `"."`.
pub fn normalize(path: &str) -> String {
    let root = root_of(path);
    let body: Vec<&str> = path[root.len()..]
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let joined = format!("{root}{}", body.join("/"));
    if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

fn root_of(path: &str) -> &'static str {
    if path.starts_with("//") && !path.starts_with("///") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    }
}

/// `PurePosixPath(path).parts`.
pub fn parts(path: &str) -> Vec<String> {
    let normalized = normalize(path);
    if normalized == "." {
        return Vec::new();
    }
    let root = root_of(&normalized);
    let mut parts: Vec<String> = Vec::new();
    if !root.is_empty() {
        parts.push(root.to_owned());
    }
    parts.extend(
        normalized[root.len()..]
            .split('/')
            .filter(|part| !part.is_empty())
            .map(str::to_owned),
    );
    parts
}

/// `str(PurePosixPath(base) / child)`.
pub fn join(base: &str, child: &str) -> String {
    if child.starts_with('/') {
        normalize(child)
    } else {
        normalize(&format!("{base}/{child}"))
    }
}

/// `PurePosixPath(path).name`.
pub fn name(path: &str) -> String {
    let normalized = normalize(path);
    let root = root_of(&normalized);
    let body = &normalized[root.len()..];
    if body.is_empty() || body == "." {
        return String::new();
    }
    body.rsplit('/').next().unwrap_or("").to_owned()
}

/// Index of the suffix dot in a name, as `PurePath.suffix` finds it.
fn suffix_dot(name: &str) -> Option<usize> {
    let dot = name.rfind('.')?;
    (dot > 0 && dot + 1 < name.len()).then_some(dot)
}

/// `PurePosixPath(path).suffix`.
pub fn suffix(path: &str) -> String {
    let name = name(path);
    suffix_dot(&name).map_or_else(String::new, |dot| name[dot..].to_owned())
}

/// `PurePosixPath(path).stem`.
pub fn stem(path: &str) -> String {
    let name = name(path);
    match suffix_dot(&name) {
        Some(dot) => name[..dot].to_owned(),
        None => name,
    }
}

/// `os.path.basename(path)`.
pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `os.path.splitext(path)[1]`: from the last dot of the last component,
/// unless only dots precede it.
pub fn splitext_ext(path: &str) -> &str {
    let sep = path.rfind('/').map_or(0, |index| index + 1);
    let Some(dot) = path.rfind('.') else {
        return "";
    };
    if dot < sep {
        return "";
    }
    if path[sep..dot].bytes().any(|b| b != b'.') {
        &path[dot..]
    } else {
        ""
    }
}

/// `str(PurePosixPath(path).relative_to(root))` when `root` is a prefix
/// by components.
pub fn relative_to(path: &str, root: &str) -> Option<String> {
    let path_parts = parts(path);
    let root_parts = parts(root);
    if path_parts.len() < root_parts.len() || path_parts[..root_parts.len()] != root_parts[..] {
        return None;
    }
    let rest = &path_parts[root_parts.len()..];
    Some(if rest.is_empty() {
        ".".to_owned()
    } else {
        rest.join("/")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_matches_pathlib() {
        for (input, expected) in [
            ("a//b", "a/b"),
            ("a/./b", "a/b"),
            ("a/b/", "a/b"),
            ("./a", "a"),
            ("a/..", "a/.."),
            ("//a", "//a"),
            ("///a", "/a"),
            ("a/b/.", "a/b"),
            ("", "."),
        ] {
            assert_eq!(normalize(input), expected, "{input:?}");
        }
        assert_eq!(parts("/a/b"), ["/", "a", "b"]);
        assert_eq!(join("/x", "/y"), "/y");
        assert_eq!(join("/x", "a\\b"), "/x/a\\b");
    }

    #[test]
    fn suffix_and_stem_match_pathlib() {
        assert_eq!(suffix("a."), "");
        assert_eq!(suffix(".a"), "");
        assert_eq!(suffix("a.."), "");
        assert_eq!(suffix("..a"), ".a");
        assert_eq!(stem("a.b."), "a.b.");
        assert_eq!(stem("x/testmod-1.0.0.jar"), "testmod-1.0.0");
    }

    #[test]
    fn splitext_matches_os_path() {
        assert_eq!(splitext_ext("a/b.json"), ".json");
        assert_eq!(splitext_ext("a/.bashrc"), "");
        assert_eq!(splitext_ext("a/..x"), "");
        assert_eq!(splitext_ext("a."), ".");
        assert_eq!(splitext_ext("a.b/c"), "");
    }
}
