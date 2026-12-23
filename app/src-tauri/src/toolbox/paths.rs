use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use moru_cli::desktop_inputs::{directory, regular_file, save_path, source};
use moru_core::golden::is_link;
use moru_translate::{JobDir, job::JOB_FILE};
use tempfile::TempDir;

use crate::{
    Environment, Lease, ToolPickKind, Workbench, detail, jobs::check_source, lock, safe_id,
};

const MAX_INPUT_FILE: u64 = 128 * 1024 * 1024;
const MAX_TREE_ENTRIES: usize = 250_000;
const MAX_TREE_DEPTH: usize = 64;

#[derive(Clone)]
pub(super) struct PickedPath {
    pub(super) path: PathBuf,
    pub(super) kind: ToolPickKind,
    /// Existing path, or the containing directory of an unused save path.
    identity: Identity,
    existing_save: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    #[cfg(any(unix, windows))]
    device: u64,
    #[cfg(any(unix, windows))]
    inode: u64,
    #[cfg(windows)]
    created: Option<u64>,
    #[cfg(not(any(unix, windows)))]
    created: Option<std::time::SystemTime>,
}

impl Identity {
    fn of(_path: &Path, metadata: &Metadata) -> Result<(Self, u64), String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Ok((
                Self {
                    device: metadata.dev(),
                    inode: metadata.ino(),
                },
                metadata.nlink(),
            ))
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = fs::OpenOptions::new()
                .access_mode(0)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(_path)
                .map_err(detail)?;
            if is_link(&file.metadata().map_err(detail)?) || is_link(metadata) {
                return Err("The selected path moved or was replaced. Choose it again.".into());
            }
            let info = winapi_util::file::information(file).map_err(detail)?;
            Ok((
                Self {
                    device: info.volume_serial_number(),
                    inode: info.file_index(),
                    created: info.creation_time(),
                },
                info.number_of_links(),
            ))
        }
        #[cfg(not(any(unix, windows)))]
        Ok((
            Self {
                created: metadata.created().ok(),
            },
            1,
        ))
    }
}

impl PickedPath {
    pub(super) fn new(
        path: &Path,
        kind: ToolPickKind,
        allow_existing_save: bool,
    ) -> Result<Self, String> {
        let (path, existing_save) = match kind {
            ToolPickKind::File | ToolPickKind::MapZip => (regular_file(path)?, false),
            ToolPickKind::Folder | ToolPickKind::OutputFolder => (directory(path)?, false),
            ToolPickKind::SaveFile if allow_existing_save && metadata(path)?.is_some() => {
                (regular_file(path)?, true)
            }
            ToolPickKind::SaveFile => (save_path(path)?, false),
        };
        path_value(&path)?;
        let authority = match kind {
            ToolPickKind::SaveFile if !existing_save => parent(&path)?,
            _ => &path,
        };
        let info = fs::symlink_metadata(authority).map_err(detail)?;
        let (identity, links) = Identity::of(authority, &info)?;
        if info.is_file() {
            // Maps are shared as zips, which are read a member at a time.
            let zip = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
            if info.len() > MAX_INPUT_FILE && !zip {
                return Err(
                    "The selected file exceeds the desktop tool's 128 MiB input limit.".into(),
                );
            }
            if existing_save {
                check_single_link(links)?;
            }
        }
        Ok(Self {
            identity,
            path,
            kind,
            existing_save,
        })
    }

    pub(super) fn recheck(&self) -> Result<(), String> {
        let current = Self::new(&self.path, self.kind, self.existing_save)?;
        if current.path != self.path
            || current.identity != self.identity
            || current.existing_save != self.existing_save
        {
            return Err("The selected path moved or was replaced. Choose it again.".into());
        }
        Ok(())
    }

    pub(super) fn existing_save(&self) -> bool {
        self.existing_save
    }
}

pub(super) fn path_value(path: &Path) -> Result<&str, String> {
    path.to_str()
        .filter(|text| !text.chars().any(char::is_control))
        .ok_or_else(|| "Choose a path with representable text and no control characters.".into())
}

pub(super) fn parent(path: &Path) -> Result<&Path, String> {
    path.parent()
        .ok_or_else(|| "Choose a path with a containing directory.".into())
}

pub(super) fn private_dir(base: &Path, prefix: &str) -> Result<TempDir, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(base).map_err(detail)
}

fn metadata(path: &Path) -> Result<Option<Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(info) => Ok(Some(info)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(detail(error)),
    }
}

fn check_single_link(links: u64) -> Result<(), String> {
    if links != 1 {
        return Err("Tool-managed files cannot be hard links.".into());
    }
    Ok(())
}

/// The CLI also visits files below some of its explicit directory arguments.
/// Check those subtrees without descending through links or special files.
fn tree(root: &Path, writable: bool) -> Result<(), String> {
    fn visit(
        dir: &Path,
        depth: usize,
        remaining: &mut usize,
        writable: bool,
    ) -> Result<(), String> {
        if depth > MAX_TREE_DEPTH {
            return Err(
                "The selected tree exceeds the desktop tool's directory depth limit.".into(),
            );
        }
        for entry in fs::read_dir(dir).map_err(detail)? {
            *remaining = remaining
                .checked_sub(1)
                .ok_or("The selected tree has too many files.")?;
            let path = entry.map_err(detail)?.path();
            let info = fs::symlink_metadata(&path).map_err(detail)?;
            if is_link(&info) {
                return Err(format!(
                    "A selected tree contains a link: {}",
                    path.display()
                ));
            }
            if info.is_dir() {
                visit(&path, depth + 1, remaining, writable)?;
            } else if !info.is_file() {
                return Err(format!(
                    "A selected tree contains a special file: {}",
                    path.display()
                ));
            } else if writable {
                check_single_link(Identity::of(&path, &info)?.1)?;
                if info.len() > MAX_INPUT_FILE {
                    return Err("A tool-managed file exceeds 128 MiB.".into());
                }
            }
        }
        Ok(())
    }
    let root = directory(root)?;
    let mut remaining = MAX_TREE_ENTRIES;
    visit(&root, 0, &mut remaining, writable)
}

pub(super) fn read_tree(root: &Path) -> Result<(), String> {
    tree(root, false)
}

fn optional_tree(path: &Path) -> Result<(), String> {
    if metadata(path)?.is_some() {
        tree(path, true)?;
    }
    Ok(())
}

fn optional_file(path: &Path) -> Result<(), String> {
    if let Some(info) = metadata(path)? {
        regular_file(path)?;
        check_single_link(Identity::of(path, &info)?.1)?;
        if info.len() > MAX_INPUT_FILE {
            return Err("A tool-managed file exceeds 128 MiB.".into());
        }
    }
    Ok(())
}

pub(super) fn memory_sidecars(path: &Path) -> Result<(), String> {
    for suffix in ["-journal", "-shm", "-wal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        optional_file(Path::new(&name))?;
    }
    Ok(())
}

/// Validate only the subpaths the selected operation may use, not account
/// credentials or unrelated jobs present in the user's app data directory.
pub(super) fn validate_data(data: &Path) -> Result<(), String> {
    if directory(data)? != data {
        return Err("The selected data directory moved. Choose it again.".into());
    }
    for folder in ["glossaries", "vanilla"] {
        optional_tree(&data.join(folder))?;
    }
    let memory = data.join("memory.sqlite3");
    optional_file(&memory)?;
    memory_sidecars(&memory)?;
    let jobs = data.join("jobs");
    if metadata(&jobs)?.is_some() {
        directory(&jobs)?;
    }
    Ok(())
}

pub(super) fn restrict_portable(wb: &Workbench, path: &Path, write: bool) -> Result<(), String> {
    if let Environment::Portable { fixture, .. } = &wb.0.environment
        && !path.starts_with(&wb.0.data)
        && (write || !path.starts_with(fixture))
    {
        return Err("The QA host only uses its disposable fixture and data directories.".into());
    }
    Ok(())
}

pub(super) fn modpack(wb: &Workbench, root: &Path) -> Result<PathBuf, String> {
    let root = source(root)?;
    if let Environment::Portable { fixture, .. } = &wb.0.environment
        && root != *fixture
        && !wb.portable_launcher_instance(&root)
    {
        return Err("The QA host can only use its configured modpack fixture.".into());
    }
    check_source(&root)?;
    if root.is_dir() {
        read_tree(&root)?;
    }
    Ok(root)
}

fn checked_job_root(data: &Path, id: &str) -> Result<PathBuf, String> {
    if !safe_id(id) {
        return Err("Invalid job ID.".into());
    }
    let root = data.join("jobs");
    directory(&root)?;
    let job = directory(&root.join(id))?;
    if job.parent() != Some(root.as_path())
        || job.file_name().and_then(|name| name.to_str()) != Some(id)
    {
        return Err("The job is not in the selected data directory.".into());
    }
    tree(&job, true)?;
    if fs::symlink_metadata(job.join(JOB_FILE))
        .map_err(detail)?
        .len()
        > 1024 * 1024
    {
        return Err("The job record exceeds the 1 MiB limit.".into());
    }
    regular_file(&job.join(JOB_FILE))?;
    Ok(root)
}

pub(super) fn job_scope(wb: &Workbench, data: &Path, id: &str) -> Result<Lease, String> {
    if !safe_id(id) {
        return Err("Invalid job ID.".into());
    }
    if data == wb.0.data {
        wb.lease(id, None)
    } else {
        wb.lease(&format!("tool-job:{}:{id}", path_value(data)?), None)
    }
}

pub(super) fn open_job(wb: &Workbench, data: &Path, id: &str) -> Result<JobDir, String> {
    restrict_portable(wb, data, true)?;
    let root = checked_job_root(data, id)?;
    let job = JobDir::open(&root, id).map_err(detail)?;
    if job.record.id != id {
        return Err("The job record does not match its ID.".into());
    }
    let valid_locale =
        |locale: &str| locale.len() <= 32 && moru_core::glossary::store::is_locale(locale);
    if !valid_locale(&job.record.source)
        || !valid_locale(&job.record.target)
        || job.record.source == job.record.target
    {
        return Err("The job record contains an invalid language pair.".into());
    }
    Ok(job)
}

/// A JSON job record is never a capability. Authorize the recorded location
/// through a separate picker or through the app's trusted current attachment.
pub(super) fn job_source(
    wb: &Workbench,
    data: &Path,
    job: &JobDir,
    explicit: Option<&Path>,
) -> Result<PathBuf, String> {
    let selected = if explicit.is_none() && data == wb.0.data {
        lock(&wb.0.selected)
            .as_ref()
            .map(|selection| selection.path.clone())
    } else {
        None
    };
    let authorized = explicit.or(selected.as_deref()).ok_or(
        "Choose the job's original modpack folder separately; a job record cannot select files.",
    )?;
    let recorded = Path::new(&job.record.modpack);
    if authorized != recorded {
        return Err("The selected modpack does not match the job's recorded source.".into());
    }
    modpack(wb, authorized)
}

pub(super) fn protect_destination(
    wb: &Workbench,
    path: &Path,
    source: Option<&Path>,
    data: &Path,
) -> Result<(), String> {
    restrict_portable(wb, path, true)?;
    if source.is_some_and(|root| path.starts_with(root))
        || lock(&wb.0.selected)
            .as_ref()
            .is_some_and(|pack| path.starts_with(&pack.path))
    {
        return Err("Choose a destination outside the source modpack.".into());
    }
    let within = |root: &Path| {
        path.starts_with(root) || root.canonicalize().is_ok_and(|root| path.starts_with(root))
    };
    if within(wb.0.environment.example()) || within(&wb.0.environment.golden_dir()) {
        return Err("Bundled resources and the QA fixture cannot be modified.".into());
    }
    if path.starts_with(data) || path.starts_with(&wb.0.data) {
        // The portable shell has exactly one disposable destination tree.
        if path.starts_with(wb.0.data.join("exports")) && wb.0.environment.portable() {
            return Ok(());
        }
        return Err("Choose a destination outside moru's data and job directories.".into());
    }
    Ok(())
}

pub(super) fn scan_cache_path(base: &Path) -> PathBuf {
    base.join("moru-scan-cache")
}

pub(super) fn scan_cache(base: &Path) -> Result<PathBuf, String> {
    let cache = scan_cache_path(base);
    match fs::create_dir(&cache) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(detail(error)),
    }
    let cache = directory(&cache)?;
    // Constrain the managed tree, including links and any interrupted scanner write.
    let mut remaining = MAX_TREE_ENTRIES;
    for entry in fs::read_dir(&cache).map_err(detail)? {
        remaining = remaining
            .checked_sub(1)
            .ok_or("The scan cache has too many files.")?;
        let entry = entry.map_err(detail)?;
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.strip_prefix("scan-"))
            .is_some_and(hex_key)
        {
            return Err("The managed scan cache contains an unexpected path.".into());
        }
        let records = directory(&entry.path())?;
        for entry in fs::read_dir(&records).map_err(detail)? {
            remaining = remaining
                .checked_sub(1)
                .ok_or("The scan cache has too many files.")?;
            let entry = entry.map_err(detail)?;
            let name = entry.file_name();
            let valid = name
                .to_str()
                .is_some_and(moru_core::scanner::cache::ScanCache::owns_filename);
            if !valid {
                return Err(
                    "The managed scan cache contains a file that is not a moru record.".into(),
                );
            }
            optional_file(&entry.path())?;
        }
    }
    Ok(cache)
}

fn hex_key(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
