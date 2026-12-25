//! Filesystem capabilities belong to the native picker, never to a path in IPC or job.json.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use moru_cli::desktop_inputs::{self, directory, regular_file, save_path};
use moru_core::text::{one_line, prefix};
use moru_core::world;
use moru_runtime::{ExportKind, PackName};
use moru_translate::review::Review;
use moru_translate::{JobDir, job::CHECKPOINT_FILE};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::Lease;
use crate::jobs::{moved_on, stamp};
use crate::{
    ExportResult, FolderPurpose, FromZip, Job, Selection, ToolPickKind, Workbench, blocking,
    detail, launchers::DirectoryIdentity, lock, path_text, write_json,
};

pub(crate) mod identity;

pub(crate) const REVOKED: &str =
    "The folder moved or was replaced. Choose the original folder again.";
const NOTE_LIMIT: usize = 64 * 1024;
/// The longest pack name moru.gg keeps, in UTF-16 units.
pub(crate) const NAME_UNITS: usize = 200;
const ICON_LIMIT: usize = 1024 * 1024;
const ICON_FILES: [&str; 2] = ["icon.png", "pack.png"];
const LOG_TAIL: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirectoryGrant {
    path: PathBuf,
    identity: DirectoryIdentity,
}

impl DirectoryGrant {
    pub(crate) fn capture(path: &Path) -> Result<Self, String> {
        Self::of(directory(path)?)
    }

    /// What a job reads: a folder, or a map's zip.
    pub(crate) fn source(path: &Path) -> Result<Self, String> {
        Self::of(desktop_inputs::source(path)?)
    }

    fn of(path: PathBuf) -> Result<Self, String> {
        let metadata = path.symlink_metadata().map_err(detail)?;
        let identity = DirectoryIdentity::read(&path, &metadata).ok_or(REVOKED)?;
        Ok(Self { path, identity })
    }

    pub(crate) fn checked(&self) -> Result<&Path, String> {
        // A folder that is gone and one whose drive is away are the same here.
        if self.path.symlink_metadata().is_err() || Self::source(&self.path)? != *self {
            return Err(REVOKED.into());
        }
        Ok(&self.path)
    }

    pub(crate) fn metadata(&self) -> InstanceMetadata {
        let Ok(path) = self.checked() else {
            return InstanceMetadata::default();
        };
        let facts = crate::maps::metadata(path).unwrap_or_else(|| instance_metadata(path));
        if self.checked().is_err() {
            InstanceMetadata::default()
        } else {
            facts
        }
    }
}

// Open fixed names without following links. On Unix walk directory descriptors; on
// Windows keep each ancestor pinned until the no-reparse-point file handle is open.
fn open_file(path: &Path) -> io::Result<File> {
    if !path.is_absolute() {
        return Err(io::Error::other("Expected a canonical path"));
    }
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open, openat};
        use std::os::unix::fs::MetadataExt;
        use std::path::Component;
        let dirs = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut handle = open("/", dirs, Mode::empty())?;
        let mut parts = path.components().skip(1).peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err(io::Error::other("Invalid component"));
            };
            let flags = if parts.peek().is_none() {
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
            } else {
                dirs
            };
            handle = openat(&handle, name, flags, Mode::empty())?;
        }
        let file = File::from(handle);
        if file.metadata()?.nlink() != 1 {
            return Err(io::Error::other("Not a private file"));
        }
        file
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut ancestors: Vec<_> = path.ancestors().skip(1).collect();
        ancestors.reverse();
        let mut pins = Vec::with_capacity(ancestors.len());
        for dir in ancestors {
            let pin = fs::OpenOptions::new()
                .access_mode(0)
                .share_mode(1)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(dir)?;
            let info = pin.metadata()?;
            if !info.is_dir() || moru_core::golden::is_link(&info) {
                return Err(io::Error::other("Untrusted parent directory"));
            }
            pins.push(pin);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .custom_flags(0x0020_0000)
            .open(path)?;
        if winapi_util::file::information(&file)?.number_of_links() != 1 {
            return Err(io::Error::other("Not a private file"));
        }
        file
    };
    let info = file.metadata()?;
    if !info.is_file() || moru_core::golden::is_link(&info) {
        return Err(io::Error::other("Not a regular file"));
    }
    Ok(file)
}

fn bounded(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = open_file(path)?;
    let len = file.metadata()?.len();
    if len > limit as u64 {
        return Err(io::Error::other("File exceeds the size limit"));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("File exceeds the size limit"));
    }
    Ok(bytes)
}

pub(crate) fn read_job_record(dir: &Path) -> Result<moru_translate::JobRecord, String> {
    let bytes = bounded(&dir.join(moru_translate::job::JOB_FILE), 1024 * 1024).map_err(detail)?;
    serde_json::from_slice(&bytes).map_err(detail)
}

/// A name or version as one clean line of at most `units` UTF-16 units; none
/// when nothing of it shows. What a pack is called is never refused.
pub(crate) fn label(value: &str, units: usize) -> Option<String> {
    let line = one_line(value);
    let kept = prefix(&line, units, usize::MAX).trim_end();
    (!kept.is_empty()).then(|| kept.to_owned())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstanceMetadata {
    pub name: Option<String>,
    pub version: Option<String>,
    pub minecraft_version: Option<String>,
    pub loader: Option<String>,
    pub icon: Option<String>,
    /// A Minecraft map, not a modpack.
    #[serde(default)]
    pub map: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zip: Option<FromZip>,
}

fn icon(path: &Path) -> Option<String> {
    thumbnail(bounded(path, ICON_LIMIT).ok()?)
}

pub(crate) fn thumbnail(bytes: Vec<u8>) -> Option<String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 8 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = reader.info().size();
    if w == 0 || h == 0 || w > 1024 || h > 1024 || reader.info().animation_control.is_some() {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    reader.finish().ok()?;
    let channels = frame.color_type.samples();
    if frame.bit_depth != png::BitDepth::Eight || frame.color_type == png::ColorType::Indexed {
        return None;
    }
    // Re-encode only pixels. Never return comments, profiles, parser input or source paths to the webview.
    let longest = w.max(h);
    let width = (w * longest.min(64) / longest).max(1);
    let height = (h * longest.min(64) / longest).max(1);
    let mut thumb = Vec::with_capacity((width * height) as usize * channels);
    for y in 0..height {
        let row = (y * h / height) * w;
        for x in 0..width {
            let start = (row + x * w / width) as usize * channels;
            thumb.extend_from_slice(&pixels[start..start + channels]);
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(frame.color_type);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(&thumb).ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(out)))
}

/// Size and modification time of every file `instance_metadata` may read. An
/// equal stamp lets a launcher listing reuse the earlier result unread.
pub(crate) type MetadataStamp =
    [Option<(u64, SystemTime)>; identity::FOLDERS * identity::FILES.len() + ICON_FILES.len()];

pub(crate) fn metadata_stamp(root: &Path) -> MetadataStamp {
    let mut files = identity::folders(root, identity::home)
        .into_iter()
        .flat_map(|folder| identity::FILES.map(|file| Some(folder.as_ref()?.join(file))))
        .chain(ICON_FILES.map(|file| Some(root.join(file))));
    std::array::from_fn(|_| {
        let info = files.next()??.symlink_metadata().ok()?;
        Some((info.len(), info.modified().ok()?))
    })
}

/// What the launcher list shows for a pack folder: what its launcher files
/// say, and its icon.
pub(crate) fn instance_metadata(root: &Path) -> InstanceMetadata {
    let pack = identity::pack_identity(root);
    InstanceMetadata {
        name: pack.called().map(str::to_owned),
        version: pack.version,
        minecraft_version: pack.minecraft_version,
        loader: pack.loader,
        icon: ICON_FILES.iter().find_map(|file| icon(&root.join(file))),
        ..InstanceMetadata::default()
    }
}

#[derive(Default)]
pub(crate) struct Presentation {
    pub(crate) display_name: Option<String>,
    pub(crate) instance: Option<InstanceMetadata>,
    pub(crate) export_directory: Option<String>,
    /// The export folder is the app's own automatic save.
    pub(crate) export_automatic: bool,
    pub(crate) can_open_instance: bool,
}

// Separate from importable job journals. Bind every note to this job's id, creation time,
// canonical location and directory identity; copying a job or a receipt grants nothing.
pub(crate) struct Notes {
    dir: PathBuf,
    key: String,
}
#[derive(Deserialize, Serialize)]
struct Note<T> {
    job: String,
    value: T,
}

impl Notes {
    pub(crate) fn new(wb: &Workbench, job: &JobDir) -> Result<Self, String> {
        if !crate::safe_id(&job.record.id) || job.dir != wb.jobs_dir().join(&job.record.id) {
            return Err("Invalid job location.".into());
        }
        let job_dir = DirectoryGrant::capture(&job.dir)?;
        let tuple = serde_json::to_vec(&(&job.record.id, job.record.created_ms, job_dir))
            .map_err(detail)?;
        let key = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, &tuple));
        Ok(Self {
            dir: wb.0.data.join("locations"),
            key,
        })
    }
    fn path(&self, kind: &str) -> PathBuf {
        self.dir.join(format!("{}-{kind}.json", self.key))
    }
    pub(crate) fn get<T: DeserializeOwned>(&self, kind: &str) -> Result<Option<T>, String> {
        let bytes = match bounded(&self.path(kind), NOTE_LIMIT) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(detail(e)),
        };
        let note: Note<T> = serde_json::from_slice(&bytes).map_err(detail)?;
        if note.job != self.key {
            return Err("The location belongs to a different job.".into());
        }
        Ok(Some(note.value))
    }
    pub(crate) fn put(&self, kind: &str, value: impl Serialize) -> Result<(), String> {
        match fs::create_dir(&self.dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(detail(e)),
        }
        if directory(&self.dir)? != self.dir {
            return Err("Invalid location store.".into());
        }
        write_json(
            &self.path(kind),
            &Note {
                job: self.key.clone(),
                value,
            },
        )
    }

    /// Remove every note of the job, whatever its kind.
    pub(crate) fn remove(&self) -> Result<(), String> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(detail(e)),
        };
        let prefix = format!("{}-", self.key);
        for entry in entries {
            let entry = entry.map_err(detail)?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".json"))
                && !entry.file_type().map_err(detail)?.is_dir()
            {
                fs::remove_file(entry.path()).map_err(detail)?;
            }
        }
        Ok(())
    }
}

/// The automatic export's kinds in receipt-mask order, with the fixed names
/// 0.1.5 gave them: its receipts record no names.
const AUTO_FILES: [(ExportKind, &str); 5] = [
    (ExportKind::ResourcePack, "resource_pack.zip"),
    (ExportKind::Overrides, "overrides.zip"),
    (
        ExportKind::ResourcePackBilingual,
        "resource_pack_bilingual.zip",
    ),
    (ExportKind::OverridesBilingual, "overrides_bilingual.zip"),
    (ExportKind::MoruLock, "moru.lock"),
];

#[derive(Serialize, Deserialize)]
struct AutoExportReceipt {
    #[serde(flatten)]
    grant: DirectoryGrant,
    present: Option<u8>,
    /// Each file's name, which follows the pack; none in 0.1.5 receipts.
    #[serde(default)]
    names: Option<BTreeMap<ExportKind, String>>,
    /// What the job held then ([`crate::jobs::stamp`]); none in the receipts
    /// of 2.0 and older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<String>,
    /// All that 2.0 compares.
    #[serde(default)]
    revision: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct ManualExport {
    #[serde(flatten)]
    grant: DirectoryGrant,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<String>,
    #[serde(default)]
    revision: Option<u64>,
}

impl AutoExportReceipt {
    fn moved_on(&self, job: &JobDir, notes: &Notes) -> Result<bool, String> {
        moved_on(
            job,
            self.stamp.as_deref(),
            self.revision,
            &notes.path("auto"),
        )
    }
}

fn auto_mask(files: &[(ExportKind, PathBuf)]) -> Result<u8, String> {
    let mut mask = 0;
    for (kind, _) in files {
        let i = AUTO_FILES
            .iter()
            .position(|(auto, _)| auto == kind)
            .ok_or("Unexpected automatic export file.")?;
        mask |= 1 << i;
    }
    Ok(mask)
}

fn export_result(
    grant: &DirectoryGrant,
    exported: Vec<(ExportKind, PathBuf)>,
    automatic: bool,
) -> Result<ExportResult, String> {
    let mut sizes = BTreeMap::new();
    let mut kinds = BTreeMap::new();
    let mut files = Vec::with_capacity(exported.len());
    for (kind, path) in exported {
        let path = regular_file(&path)?;
        if path.parent() != Some(&grant.path) {
            return Err("Export files have different directories.".into());
        }
        let size = open_file(&path)
            .map_err(detail)?
            .metadata()
            .map_err(detail)?
            .len();
        if size == 0 {
            return Err("An exported file is empty.".into());
        }
        let name = dunce::simplified(&path)
            .to_str()
            .ok_or("Non-Unicode export file name.")?
            .to_owned();
        sizes.insert(name.clone(), size);
        kinds.insert(name.clone(), kind);
        files.push(name);
    }
    let directory = dunce::simplified(grant.checked()?)
        .to_str()
        .ok_or("Non-Unicode export directory.")?
        .to_owned();
    Ok(ExportResult {
        pictures: 0,
        directory,
        files,
        sizes,
        kinds,
        automatic,
        open_error: None,
        withheld: None,
    })
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Instance {
    pub(crate) grant: DirectoryGrant,
    pub(crate) metadata: InstanceMetadata,
}

impl Workbench {
    pub(crate) fn bind_job_instance(
        &self,
        job: &JobDir,
        selected: &Selection,
    ) -> Result<(), String> {
        if selected.grant.checked()? != Path::new(&job.record.modpack) {
            return Err(REVOKED.into());
        }
        Notes::new(self, job)?.put(
            "instance",
            Instance {
                grant: selected.grant.clone(),
                metadata: selected.metadata.clone(),
            },
        )
    }

    pub(crate) fn check_bound_instance(&self, job: &JobDir) -> Result<(), String> {
        if let Some(instance) = Notes::new(self, job)?.get::<Instance>("instance")? {
            self.check_instance(&instance.grant, Some(job))?;
        }
        Ok(())
    }

    fn check_instance(&self, grant: &DirectoryGrant, job: Option<&JobDir>) -> Result<(), String> {
        let path = grant.checked()?;
        if job.is_some_and(|job| path != Path::new(&job.record.modpack)) {
            return Err(REVOKED.into());
        }
        if !self.may_read(path) {
            return Err(REVOKED.into());
        }
        Ok(())
    }

    pub(crate) fn instance_for(&self, job: &JobDir, notes: &Notes) -> Result<Instance, String> {
        let mut instance = match notes.get::<Instance>("instance")? {
            Some(instance) => instance,
            None => {
                // Legacy jobs must match an independently authorized current attachment.
                let selected = self.selection()?;
                Instance {
                    grant: selected.grant,
                    metadata: selected.metadata,
                }
            }
        };
        self.check_instance(&instance.grant, Some(job))?;
        // Never turn an edited local metadata note into a remote image request.
        instance.metadata.icon = instance
            .metadata
            .icon
            .filter(|v| v.starts_with("data:image/png;base64,"));
        Ok(instance)
    }

    /// Inspect the last automatic package only. Opening a panel never starts
    /// an export, walks a user directory or silently substitutes a manual subset.
    pub async fn export_manifest(&self, id: String) -> Result<Option<ExportResult>, String> {
        let wb = self.clone();
        blocking(move || {
            let job = wb.open_job(&id)?;
            let notes = Notes::new(&wb, &job)?;
            let Some(receipt) = notes.get::<AutoExportReceipt>("auto")? else {
                return Ok(None);
            };
            Ok(wb.auto_manifest(&job, receipt).ok())
        })
        .await
    }

    fn auto_manifest(
        &self,
        job: &JobDir,
        receipt: AutoExportReceipt,
    ) -> Result<ExportResult, String> {
        self.check_export(job, &receipt.grant, false)?;
        let root = receipt.grant.checked()?;
        let mut files = Vec::with_capacity(AUTO_FILES.len());
        if let Some(names) = &receipt.names {
            for (kind, name) in names {
                let path = root.join(name);
                path.symlink_metadata().map_err(detail)?;
                files.push((*kind, path));
            }
        } else {
            for (index, (kind, name)) in AUTO_FILES.iter().enumerate() {
                // 0.1.5 used the five fixed names; the oldest receipts stored
                // just the directory identity. Probe only those names.
                if receipt.present.is_some_and(|mask| mask & (1 << index) == 0) {
                    continue;
                }
                let path = root.join(name);
                match path.symlink_metadata() {
                    Err(e) if receipt.present.is_none() && e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(detail(e)),
                    Ok(_) => files.push((*kind, path)),
                }
            }
        }
        let mask = auto_mask(&files)?;
        if mask & 0b11 == 0 || mask & 0b10000 == 0 || mask & 3 != (mask >> 2) & 3 {
            return Err("Incomplete automatic export.".into());
        }
        export_result(&receipt.grant, files, true)
    }

    pub(crate) fn finish_export(
        &self,
        job: &JobDir,
        picked: &DirectoryGrant,
        files: Vec<(ExportKind, PathBuf)>,
        manual: bool,
    ) -> Result<ExportResult, String> {
        let parent = picked.checked()?;
        let target = files
            .first()
            .and_then(|(_, path)| path.parent())
            .ok_or("No files were exported.")?;
        let grant = DirectoryGrant::capture(target)?;
        if grant.path.parent() != Some(parent) {
            return Err("Invalid export directory.".into());
        }
        self.check_export(job, &grant, manual)?;
        // The automatic receipt keeps each file's name: names follow the pack.
        let auto = if manual {
            None
        } else {
            let names = files
                .iter()
                .map(|(kind, path)| Some((*kind, path.file_name()?.to_str()?.to_owned())))
                .collect::<Option<BTreeMap<_, _>>>()
                .ok_or("Non-Unicode export file name.")?;
            Some((auto_mask(&files)?, names))
        };
        let mut result = export_result(&grant, files, !manual)?;
        let notes = Notes::new(self, job)?;
        // The caller holds the job lease, so no review change lands in between.
        let revision = Some(Review::new(job).revision().map_err(detail)?);
        let stamp = stamp(job)?;
        if let Some((mask, names)) = auto {
            notes.put(
                "auto",
                AutoExportReceipt {
                    grant,
                    present: Some(mask),
                    names: Some(names),
                    stamp,
                    revision,
                },
            )?;
        } else {
            notes.put(
                "manual",
                ManualExport {
                    grant: grant.clone(),
                    stamp,
                    revision,
                },
            )?;
            // A launch failure does not undo a committed export. Never resolve a
            // previous receipt or dispatch a path supplied by the renderer.
            result.open_error = picked
                .checked()
                .and_then(|_| grant.checked())
                .and_then(|path| self.0.shell.open_directory(path))
                .err();
        }
        Ok(result)
    }

    fn check_export(
        &self,
        job: &JobDir,
        grant: &DirectoryGrant,
        manual: bool,
    ) -> Result<(), String> {
        let path = grant.checked()?;
        let map = Path::new(&job.record.modpack);
        // A map's copy goes beside it; a zip is known by the folder it is in.
        let beside =
            job.record.options.map && (path.parent() == map.parent() || Some(path) == map.parent());
        if (!manual && path.parent() != Some(job.dir.join("exports").as_path()))
            || (manual
                && (path.starts_with(map)
                    || self.0.environment.portable()
                        && !beside
                        && !path
                            .strip_prefix(self.0.data.join("exports"))
                            .is_ok_and(|inside| inside.components().count() <= 1)))
        {
            return Err("Invalid export location.".into());
        }
        Ok(())
    }

    /// Remember the folder of a map's copy as the job's export.
    pub(crate) fn keep_map_copy(
        &self,
        job: &JobDir,
        folder: &Path,
    ) -> Result<DirectoryGrant, String> {
        let grant = DirectoryGrant::capture(folder)?;
        self.check_export(job, &grant, true)?;
        Notes::new(self, job)?.put(
            "manual",
            ManualExport {
                grant: grant.clone(),
                stamp: stamp(job)?,
                revision: Some(Review::new(job).revision().map_err(detail)?),
            },
        )?;
        Ok(grant)
    }

    /// The fresher export folder, and whether it is the automatic one.
    fn export_for(&self, job: &JobDir, notes: &Notes) -> Result<(DirectoryGrant, bool), String> {
        let manual = notes.get::<ManualExport>("manual")?;
        let auto = notes.get::<AutoExportReceipt>("auto")?;
        // The folder the person picked, unless only the app's own is still
        // what the job holds.
        let (grant, manual) = match (manual, auto) {
            (Some(picked), Some(auto))
                if moved_on(
                    job,
                    picked.stamp.as_deref(),
                    picked.revision,
                    &notes.path("manual"),
                )? && !auto.moved_on(job, notes)? =>
            {
                (auto.grant, false)
            }
            (Some(picked), _) => (picked.grant, true),
            (None, Some(auto)) => (auto.grant, false),
            (None, None) => return Err("No exported folder is available for this job.".into()),
        };
        self.check_export(job, &grant, manual)?;
        Ok((grant, !manual))
    }

    /// Rebuild the automatic export when the translation changed after it, or
    /// once when it predates player names (0.1.5: fixed names, the lock
    /// inside its ZIPs), and return the new one; `None` when there is none or
    /// it is current. The new folder appears whole and takes the old one's
    /// place, or a free name beside it when the old folder cannot move; then
    /// the receipt follows and a leftover old folder is removed. A failure
    /// keeps the old export and its receipt.
    pub(crate) fn refresh_auto_export(&self, job: &JobDir) -> Result<Option<ExportResult>, String> {
        let notes = Notes::new(self, job)?;
        let Some(previous) = notes.get::<AutoExportReceipt>("auto")? else {
            return Ok(None);
        };
        if previous.names.is_some() && !previous.moved_on(job, &notes)? {
            return Ok(None);
        }
        let fresh = self.export_into(job, &job.dir.join("exports"))?;
        // A folder swapped in under the old name fails the old identity check.
        if self.check_export(job, &previous.grant, false).is_ok()
            && let Ok(old) = previous.grant.checked()
        {
            // Best effort: the receipt already points at the new folder.
            let _ = fs::remove_dir_all(old);
        }
        Ok(Some(fresh))
    }

    /// The automatic export folder the receipt names, while it is still ours.
    pub(crate) fn auto_folder(&self, job: &JobDir) -> Option<PathBuf> {
        let receipt = Notes::new(self, job)
            .ok()?
            .get::<AutoExportReceipt>("auto")
            .ok()??;
        self.check_export(job, &receipt.grant, false).ok()?;
        receipt.grant.checked().ok().map(Path::to_owned)
    }

    /// Ask for the resource pack that was chosen for the job's map and is not
    /// there any more.
    async fn relocate_map_pack(
        &self,
        mut job: JobDir,
        lease: Lease,
    ) -> Result<Option<Job>, String> {
        let was = job.record.options.map_pack.as_deref().unwrap_or_default();
        let zipped = Path::new(was).extension();
        let zipped = zipped.is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        let Some(path) = self.pick_map_pack(zipped).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            job.record.options.map_pack = Some(path_text(&this.map_pack_at(&path)?));
            job.save().map_err(detail)?;
            drop(lease);
            this.job_found(&job)?;
            this.view(&job, true).map(Some)
        })
        .await
    }

    /// The job's pack is somewhere else now: the person picks its folder, and
    /// the job goes on there. `None` when they pick none.
    pub async fn relocate_job(&self, id: String) -> Result<Option<Job>, String> {
        const OTHER: &str = "other-pack: This is another pack than the job's.";
        let lease = self.lease_for_change(&id, None).await?;
        let job = self.fetch_job(id.clone()).await?;
        if let Some(pack) = &job.record.options.map_pack
            && world::check_pack(Path::new(pack)).is_err()
        {
            return self.relocate_map_pack(job, lease).await;
        }
        // A map can be one file.
        let was = Path::new(&job.record.modpack).extension();
        let zipped = was.is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        let picked = match zipped && job.record.options.map {
            true => self.pick_zip().await?,
            false => self.pick(FolderPurpose::Modpack).await?,
        };
        let Some(path) = picked else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let mut job = job;
            let grant = DirectoryGrant::source(&path.canonicalize().map_err(detail)?)?;
            let found = grant.metadata();
            let notes = Notes::new(&this, &job)?;
            let before = notes
                .get::<Instance>("instance")?
                .map(|instance| instance.metadata);
            let renamed = before
                .and_then(|before| before.name)
                .is_some_and(|name| found.name.as_ref() != Some(&name));
            if renamed || found.map != job.record.options.map {
                return Err(OTHER.into());
            }
            job.record.modpack = path_text(&grant.path);
            let instance = Instance {
                grant,
                metadata: found,
            };
            notes.put("instance", instance)?;
            if job.checkpoint.exists() {
                job.checkpoint
                    .moved(moru_translate::run::checkpoint_header(&job.record))
                    .map_err(detail)?;
            }
            job.save().map_err(detail)?;
            drop(lease);
            this.job_found(&job)?;
            this.view(&job, true).map(Some)
        })
        .await
    }

    /// The name the person gave the job.
    pub(crate) fn given_name(&self, job: &JobDir) -> Option<String> {
        Notes::new(self, job)
            .and_then(|notes| notes.get::<String>("name"))
            .ok()?
    }

    pub(crate) fn job_locations(&self, job: &JobDir) -> Presentation {
        let Ok(notes) = Notes::new(self, job) else {
            return Presentation::default();
        };
        let instance = self.instance_for(job, &notes).ok().map(|i| i.metadata);
        let export = self.export_for(job, &notes).ok();
        Presentation {
            display_name: self.given_name(job),
            export_directory: export
                .as_ref()
                .and_then(|(grant, _)| dunce::simplified(&grant.path).to_str().map(str::to_owned)),
            export_automatic: export.is_some_and(|(_, automatic)| automatic),
            can_open_instance: instance.is_some(),
            instance,
        }
    }

    /// The pack's launcher name and version from when the job started, for
    /// export names; the folder name when the instance is unknown.
    pub(crate) fn export_name(&self, job: &JobDir) -> PackName {
        match Notes::new(self, job).and_then(|notes| self.instance_for(job, &notes)) {
            Ok(Instance {
                metadata:
                    InstanceMetadata {
                        name: Some(name),
                        version,
                        ..
                    },
                ..
            }) => PackName { name, version },
            _ => PackName::folder(job),
        }
    }

    pub async fn open_export_folder(&self, id: String) -> Result<(), String> {
        let wb = self.clone();
        blocking(move || {
            let job = wb.open_job(&id)?;
            let (grant, _) = wb.export_for(&job, &Notes::new(&wb, &job)?)?;
            wb.0.shell.open_directory(grant.checked()?)
        })
        .await
    }

    pub async fn open_instance_folder(&self, id: Option<String>) -> Result<(), String> {
        let wb = self.clone();
        blocking(move || {
            let grant = if let Some(id) = id {
                let job = wb.open_job(&id)?;
                wb.instance_for(&job, &Notes::new(&wb, &job)?)?.grant
            } else {
                let selected = wb.selection()?;
                wb.check_instance(&selected.grant, None)?;
                selected.grant
            };
            let path = grant.checked()?;
            // A map's zip shows in the folder it is in.
            let folder = if path.is_file() { path.parent() } else { None };
            wb.0.shell.open_directory(folder.unwrap_or(path))
        })
        .await
    }

    pub async fn rename_job(&self, id: String, name: String) -> Result<Job, String> {
        let wb = self.clone();
        blocking(move || {
            let name = label(&name, NAME_UNITS).ok_or("Enter a job name.")?;
            let job = wb.open_job(&id)?;
            Notes::new(&wb, &job)?.put("name", name)?;
            wb.job_named(&job)?;
            wb.view(&job, true)
        })
        .await
    }

    pub async fn save_job_log(&self, id: String) -> Result<bool, String> {
        let job = self.fetch_job(id).await?;
        let title = match self.settings().ui_locale.as_str() {
            "en" => "Save job log",
            "ja" => "ジョブログを保存",
            "zh-CN" => "保存任务日志",
            _ => "작업 로그 저장",
        };
        let Some(path) = self.pick_tool(ToolPickKind::SaveFile, title.into()).await? else {
            return Ok(false);
        };
        let wb = self.clone();
        blocking(move || {
            let appended_extension = path.extension().is_none();
            let path = if appended_extension {
                path.with_extension("log")
            } else {
                path
            };
            if !path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("log") || s.eq_ignore_ascii_case("txt"))
            {
                return Err("Choose a .log or .txt file.".into());
            }
            let exists = match path.symlink_metadata() {
                Ok(_) => true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(detail(e)),
            };
            if exists && appended_extension {
                return Err("Select the existing .log file explicitly to replace it.".into());
            }
            let dest = if exists {
                regular_file(&path)?
            } else {
                save_path(&path)?
            };
            let parent = dest.parent().ok_or("Missing save directory.")?;
            let restricted = if wb.0.environment.portable() {
                parent != wb.0.data.join("exports")
            } else {
                dest.starts_with(&wb.0.data)
            };
            if restricted || dest.starts_with(&job.record.modpack) {
                return Err(
                    "Choose a log destination outside the source and application data.".into(),
                );
            }
            let grant = DirectoryGrant::capture(parent)?;
            let summary = job_log(&job, &wb)?;
            let mut file = tempfile::NamedTempFile::new_in(grant.checked()?).map_err(detail)?;
            file.write_all(summary.as_bytes()).map_err(detail)?;
            file.as_file().sync_all().map_err(detail)?;
            grant.checked()?;
            if exists {
                regular_file(&dest)?;
                file.persist(dest).map_err(detail)?;
            } else {
                file.persist_noclobber(dest).map_err(detail)?;
            }
            Ok(true)
        })
        .await
    }
}

// A fixed-size projection of persisted events. Never copy free-form messages, names,
// paths, provider endpoints, source text, translated text, prompts or journal rows.
fn job_log(job: &JobDir, wb: &Workbench) -> Result<String, String> {
    let mut counts = [0_u32; 5];
    let kinds = ["begin", "plan", "batch", "usage", "end"];
    let mut partial = false;
    match open_file(&job.dir.join(CHECKPOINT_FILE)) {
        Ok(mut file) => {
            let len = file.metadata().map_err(detail)?.len();
            partial = len > LOG_TAIL;
            file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL)))
                .map_err(detail)?;
            let mut tail = Vec::with_capacity(len.min(LOG_TAIL) as usize);
            file.take(LOG_TAIL).read_to_end(&mut tail).map_err(detail)?;
            #[derive(Deserialize)]
            struct Event<'a> {
                t: &'a str,
            }
            for line in tail.split(|b| *b == b'\n').skip(usize::from(partial)) {
                if let Ok(evt) = serde_json::from_slice::<Event<'_>>(line)
                    && let Some(i) = kinds.iter().position(|&kind| kind == evt.t)
                {
                    counts[i] += 1;
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(detail(e)),
    }
    let rec = &job.record;
    let state = if rec.state == moru_translate::JobState::Running
        && !lock(&wb.0.operations)
            .get(&rec.id)
            .is_some_and(Option::is_some)
    {
        "interrupted"
    } else {
        rec.state.as_str()
    };
    let events: BTreeMap<_, _> = kinds.into_iter().zip(counts).collect();
    serde_json::to_string_pretty(
        &serde_json::json!({"state":state,"created_ms":rec.created_ms,"updated_ms":rec.updated_ms,
        "calls":rec.usage.calls,"input_tokens":rec.usage.input,"output_tokens":rec.usage.output,
        "checkpoint_events":events,"tail_only":partial}),
    )
    .map_err(detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Environment;
    use crate::{FolderPurpose, Shell};
    use moru_translate::{JobRecord, JobState};
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Picker {
        folder: Mutex<Option<PathBuf>>,
        save: Mutex<Option<PathBuf>>,
        opened: Mutex<Vec<PathBuf>>,
        open_failure: Mutex<Option<String>>,
    }
    impl Shell for Picker {
        fn pick_folder(&self, _: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
            Ok(lock(&self.folder).clone())
        }
        fn pick_tool_path(&self, kind: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
            assert_eq!(kind, ToolPickKind::SaveFile);
            Ok(lock(&self.save).clone())
        }
        fn open_directory(&self, path: &Path) -> Result<(), String> {
            lock(&self.opened).push(path.into());
            lock(&self.open_failure).take().map_or(Ok(()), Err)
        }
        fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
            panic!("opening an approved folder never requires confirmation")
        }
        fn open_browser(&self, _: &url::Url) -> Result<(), String> {
            panic!("not a browser action")
        }
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        pack: PathBuf,
        data: PathBuf,
        shell: Arc<Picker>,
    }
    impl Fixture {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let pack = root.join("pack");
            let data = root.join("data");
            fs::create_dir(&pack).unwrap();
            fs::create_dir_all(data.join("exports")).unwrap();
            Self {
                _tmp: tmp,
                pack,
                data,
                shell: Default::default(),
            }
        }
        fn open(&self) -> Workbench {
            Workbench::new(
                self.data.clone(),
                Environment::Portable {
                    fixture: self.pack.clone(),
                    model_origin: None,
                    web_origin: None,
                },
                self.shell.clone(),
            )
            .unwrap()
        }
        fn job(&self, wb: &Workbench, id: &str) -> JobDir {
            self.job_in(wb, id, "ko_kr")
        }
        fn job_in(&self, wb: &Workbench, id: &str, target: &str) -> JobDir {
            JobDir::create(
                &wb.jobs_dir(),
                JobRecord {
                    id: id.into(),
                    modpack: self.pack.to_str().unwrap().into(),
                    source: "en_us".into(),
                    target: target.into(),
                    model: "private-model-url".into(),
                    options: Default::default(),
                    state: JobState::Paused,
                    pause: None,
                    usage: Default::default(),
                    created_ms: 10,
                    updated_ms: 20,
                },
            )
            .unwrap()
        }
    }

    #[tokio::test]
    async fn manual_export_opens_exact_child_and_retains_prior_receipt_across_failure_cancel_and_restart()
     {
        let f = Fixture::new();
        let wb = f.open();
        let job = f.job(&wb, "one");
        let other = f.job(&wb, "two");
        let out = f.data.join("exports");
        let root = DirectoryGrant::capture(&out).unwrap();
        let auto = job.dir.join("exports");
        fs::create_dir_all(auto.join("moru-default")).unwrap();
        let auto_file = auto.join("moru-default/resource_pack.zip");
        fs::write(&auto_file, b"auto").unwrap();
        let auto_bilingual = auto.join("moru-default/resource_pack_bilingual.zip");
        let auto_lock = auto.join("moru-default/moru.lock");
        fs::write(&auto_bilingual, b"bilingual").unwrap();
        fs::write(&auto_lock, b"lock").unwrap();
        let auto_files = vec![
            (ExportKind::ResourcePack, auto_file),
            (ExportKind::ResourcePackBilingual, auto_bilingual),
            (ExportKind::MoruLock, auto_lock.clone()),
        ];
        wb.finish_export(
            &job,
            &DirectoryGrant::capture(&auto).unwrap(),
            auto_files.clone(),
            false,
        )
        .unwrap();
        assert!(lock(&f.shell.opened).is_empty());
        assert!(wb.job_locations(&job).export_automatic);
        wb.open_export_folder("one".into()).await.unwrap();

        let target = out.join("Fixture 한글패치");
        fs::create_dir(&target).unwrap();
        let archive = target.join("Fixture 한글패치.zip");
        fs::write(&archive, b"actual bytes").unwrap();
        let result = wb
            .finish_export(
                &job,
                &root,
                vec![(ExportKind::ResourcePack, archive.clone())],
                true,
            )
            .unwrap();
        assert_eq!(
            result.directory,
            dunce::simplified(&target).to_str().unwrap()
        );
        let visible = dunce::simplified(&archive).to_str().unwrap();
        assert_eq!(result.files, [visible]);
        assert_eq!(result.sizes[visible], 12);
        assert_eq!(result.kinds[visible], ExportKind::ResourcePack);
        assert!(result.open_error.is_none() && !result.automatic);
        // The folder the person chose wins a tie with the automatic save.
        assert!(!wb.job_locations(&job).export_automatic);
        assert_eq!(
            lock(&f.shell.opened).as_slice(),
            &[auto.join("moru-default"), target.clone()]
        );
        assert!(wb.export_job("one".into(), None).await.unwrap().is_none());
        *lock(&f.shell.folder) = Some(out.clone());
        // No source translations, so a real export fails and cannot replace the old receipt.
        assert!(wb.export_job("one".into(), None).await.is_err());
        assert!(wb.finish_export(&job, &root, vec![], true).is_err());
        assert!(
            wb.finish_export(
                &job,
                &root,
                vec![(ExportKind::ResourcePack, out.join("missing"))],
                true
            )
            .is_err()
        );
        wb.finish_export(
            &job,
            &DirectoryGrant::capture(&auto).unwrap(),
            auto_files,
            false,
        )
        .unwrap();
        drop(wb);
        let wb = f.open();
        let manifest = wb.export_manifest("one".into()).await.unwrap().unwrap();
        assert_eq!(
            manifest.directory,
            dunce::simplified(&auto.join("moru-default"))
                .to_str()
                .unwrap()
        );
        assert_eq!(manifest.files.len(), 3);
        let lock_path = dunce::simplified(&auto_lock).to_str().unwrap();
        assert_eq!(manifest.sizes[lock_path], 4);
        assert_eq!(manifest.kinds[lock_path], ExportKind::MoruLock);
        assert!(manifest.automatic);
        assert!(wb.export_manifest("two".into()).await.unwrap().is_none());
        fs::remove_file(&auto_lock).unwrap();
        assert!(wb.export_manifest("one".into()).await.unwrap().is_none());
        assert_eq!(lock(&f.shell.opened).len(), 2);
        wb.open_export_folder("one".into()).await.unwrap();
        assert_eq!(
            *lock(&f.shell.opened),
            [auto.join("moru-default"), target.clone(), target.clone()]
        );
        assert!(wb.open_export_folder("two".into()).await.is_err());
        let note = Notes::new(&wb, &job).unwrap().path("manual");
        fs::copy(note, Notes::new(&wb, &other).unwrap().path("manual")).unwrap();
        assert!(wb.open_export_folder("two".into()).await.is_err());
        fs::rename(&target, out.join("original")).unwrap();
        fs::create_dir(&target).unwrap();
        assert!(wb.open_export_folder("one".into()).await.is_err());
        assert!(wb.job_locations(&job).export_directory.is_none());
        assert!(
            wb.open_export_folder("https://evil.invalid".into())
                .await
                .is_err()
        );
        assert_eq!(lock(&f.shell.opened).len(), 3);
    }

    #[tokio::test]
    async fn real_manual_export_dispatches_once_per_committed_child_even_if_opener_fails() {
        let f = Fixture::new();
        let wb = f.open();
        let job = f.job(&wb, "manual");
        let file = "kubejs/assets/pack/lang/en_us.json";
        fs::create_dir_all(f.pack.join(file).parent().unwrap()).unwrap();
        fs::write(f.pack.join(file), br#"{"gui.book":"Read the book"}"#).unwrap();
        job.write_result(&serde_json::json!({
            "job": "manual",
            "entries": [{"file":file, "key":"gui.book", "source_text":"Read the book",
                "translated_text":"책 읽기", "errors":[], "status":"passed"}],
            "stats": moru_translate::Stats { total_entries: 1, ..Default::default() }
        }))
        .unwrap();
        let out = f.data.join("exports");
        *lock(&f.shell.folder) = Some(out.clone());
        let note = Notes::new(&wb, &job).unwrap().path("manual");
        fs::create_dir_all(&note).unwrap(); // Prevent committing the receipt.
        assert!(wb.export_job("manual".into(), None).await.is_err());
        assert!(lock(&f.shell.opened).is_empty());
        fs::remove_dir(&note).unwrap();

        let first = wb.export_job("manual".into(), None).await.unwrap().unwrap();
        assert!(first.open_error.is_none());
        assert_eq!(lock(&f.shell.opened).len(), 1);
        assert!(dunce::simplified(&lock(&f.shell.opened)[0]) == Path::new(&first.directory));

        *lock(&f.shell.open_failure) = Some("File manager unavailable.".into());
        let retry = wb.export_job("manual".into(), None).await.unwrap().unwrap();
        assert_eq!(
            retry.open_error.as_deref(),
            Some("File manager unavailable.")
        );
        let child = Path::new(&retry.directory);
        assert!(first.directory != retry.directory);
        assert!(child.parent() == Some(dunce::simplified(&out)));
        assert!(!retry.files.is_empty());
        assert!(retry.files.iter().all(|name| {
            let path = Path::new(name);
            path.parent() == Some(child) && path.is_file() && retry.sizes[name] > 0
        }));
        assert_eq!(lock(&f.shell.opened).len(), 2);
        assert!(dunce::simplified(&lock(&f.shell.opened)[1]) == child);
        drop(wb);
        let wb = f.open();
        assert!(
            wb.job_locations(&job).export_directory.as_deref() == Some(retry.directory.as_str())
        );
        assert_eq!(lock(&f.shell.opened).len(), 2); // Merely loading a receipt does not retry.
        wb.open_export_folder("manual".into()).await.unwrap();
        assert_eq!(lock(&f.shell.opened).len(), 3);
        assert!(dunce::simplified(&lock(&f.shell.opened)[2]) == child);

        // A picked folder that is a link stands for the folder behind it, and
        // one that is gone is named.
        #[cfg(unix)]
        {
            let link = f.data.join("desktop");
            std::os::unix::fs::symlink(&out, &link).unwrap();
            *lock(&f.shell.folder) = Some(link);
            let linked = wb.export_job("manual".into(), None).await.unwrap().unwrap();
            assert_eq!(Path::new(&linked.directory).parent(), Some(out.as_path()));
        }
        let gone = f.data.join("gone");
        *lock(&f.shell.folder) = Some(gone.clone());
        assert_eq!(
            wb.export_job("manual".into(), None).await.err().unwrap(),
            format!("{}: not found", dunce::simplified(&gone).display())
        );
    }

    #[tokio::test]
    async fn rename_and_log_never_change_the_source_and_only_picked_directories_can_open() {
        let f = Fixture::new();
        let wb = f.open();
        let job = f.job(&wb, "history");
        assert!(
            wb.open_instance_folder(Some("history".into()))
                .await
                .is_err()
        );
        fs::write(f.pack.join("manifest.json"), br#"{"manifestType":"minecraftModpack","name":"Local Pack","version":"2.0","minecraft":{"version":"1.21","modLoaders":[{"id":"neoforge-21"}]}}"#).unwrap();
        wb.select(f.pack.clone(), false).unwrap();
        assert_eq!(
            wb.selection().unwrap().metadata.loader.as_deref(),
            Some("neoforge-21")
        );
        wb.open_instance_folder(None).await.unwrap();
        wb.open_instance_folder(Some("history".into()))
            .await
            .unwrap();
        wb.bind_job_instance(&job, &wb.selection().unwrap())
            .unwrap();
        let wb = f.open();
        wb.open_instance_folder(Some("history".into()))
            .await
            .unwrap();
        let renamed = wb
            .rename_job("history".into(), "  테스트  ".into())
            .await
            .unwrap();
        assert_eq!(renamed.display_name.as_deref(), Some("테스트"));
        assert_eq!(renamed.modpack, f.pack.to_str().unwrap());
        assert_eq!(
            renamed.instance.unwrap().name.as_deref(),
            Some("Local Pack")
        );
        for (typed, kept) in [
            ("\u{202e}Remain  [Zombie]\n".to_owned(), "Remain [Zombie]"),
            ("가".repeat(201), "가".repeat(200).as_str()),
        ] {
            let renamed = wb.rename_job("history".into(), typed).await.unwrap();
            assert_eq!(renamed.display_name.as_deref(), Some(kept));
        }
        assert!(
            wb.rename_job("history".into(), " \u{202e}\n".into())
                .await
                .is_err()
        );
        job.checkpoint
            .start(serde_json::json!({"prompt":"private conversation","model":"private-model-url"}))
            .unwrap();
        job.checkpoint
            .record_end("paused", Some("user"), Some("private diagnostic"))
            .unwrap();
        assert!(!wb.save_job_log("history".into()).await.unwrap());
        let path = f.data.join("exports/run.log");
        *lock(&f.shell.save) = Some(path.clone());
        assert!(wb.save_job_log("history".into()).await.unwrap());
        let log = fs::read_to_string(path).unwrap();
        assert!(!log.contains("private"));
        let log: Value = serde_json::from_str(&log).unwrap();
        assert_eq!(log["checkpoint_events"]["begin"], 1);
        assert_eq!(log["checkpoint_events"]["end"], 1);
        assert_eq!(log["state"], "paused");
        *lock(&f.shell.save) = Some(f._tmp.path().join("outside.log"));
        assert!(wb.save_job_log("history".into()).await.is_err());
        assert!(!f._tmp.path().join("outside.log").exists());
        fs::rename(&f.pack, f._tmp.path().join("old-pack")).unwrap();
        fs::create_dir(&f.pack).unwrap();
        assert!(
            wb.open_instance_folder(Some("history".into()))
                .await
                .is_err()
        );
        assert!(!wb.job_locations(&job).can_open_instance);
        assert_eq!(lock(&f.shell.opened).len(), 3);
    }

    #[test]
    fn local_art_reads_only_known_bounded_files_and_returns_sanitized_pixels() {
        let f = Fixture::new();
        let path = f.pack.join("icon.png");
        let mut bytes = Vec::new();
        let mut png = png::Encoder::new(&mut bytes, 2, 1);
        png.set_color(png::ColorType::Indexed);
        png.set_palette(vec![32, 64, 96]);
        png.add_text_chunk("Comment".into(), "private thumbnail text".into())
            .unwrap();
        png.write_header()
            .unwrap()
            .write_image_data(&[0, 0])
            .unwrap();
        fs::write(&path, bytes).unwrap();
        let thumb = instance_metadata(&f.pack).icon.unwrap();
        let png = STANDARD
            .decode(thumb.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        assert!(!png.windows(7).any(|s| s == b"private"));
        fs::write(&path, b"https://example.org/image.png").unwrap();
        assert!(instance_metadata(&f.pack).icon.is_none());
        fs::remove_file(&path).unwrap();
        let big = File::create(&path).unwrap();
        big.set_len(ICON_LIMIT as u64 + 1).unwrap();
        assert!(instance_metadata(&f.pack).icon.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn metadata_does_not_follow_symlinks_or_hardlinks() {
        let f = Fixture::new();
        let outside = f._tmp.path().join("unrelated");
        fs::write(
            &outside,
            br#"{"manifestType":"minecraftModpack","name":"Never read"}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, f.pack.join("manifest.json")).unwrap();
        fs::hard_link(&outside, f.pack.join("minecraftinstance.json")).unwrap();
        assert_eq!(instance_metadata(&f.pack).name.as_deref(), Some("pack"));
        let alias = f._tmp.path().join("alias");
        std::os::unix::fs::symlink(&f.pack, &alias).unwrap();
        assert!(DirectoryGrant::capture(&alias).is_err());
    }

    #[tokio::test]
    async fn review_changes_rebuild_the_automatic_export_under_its_name_and_keep_it_on_failure() {
        use moru_core::archive::Archive;
        use moru_translate::job::source_digest;
        use moru_translate::review::{ManualEdit, RowId};

        let f = Fixture::new();
        let wb = f.open();
        let job = f.job(&wb, "auto");
        let file = "kubejs/assets/pack/lang/en_us.json";
        fs::create_dir_all(f.pack.join(file).parent().unwrap()).unwrap();
        fs::write(
            f.pack.join(file),
            br#"{"gui.open":"Open the gate","gui.close":"Close the gate"}"#,
        )
        .unwrap();
        job.write_result(&serde_json::json!({
            "job": "auto",
            "entries": [
                {"file": file, "key": "gui.open", "source_text": "Open the gate",
                    "translated_text": "문 열기", "errors": [], "status": "passed"},
                {"file": file, "key": "gui.close", "source_text": "Close the gate",
                    "translated_text": null, "errors": [], "status": "failed"},
            ],
            "stats": moru_translate::Stats { total_entries: 2, ..Default::default() }
        }))
        .unwrap();
        let first = wb.export_into(&job, &job.dir.join("exports")).unwrap();
        // A job without launcher metadata is named after its folder.
        assert!(first.directory.ends_with("pack 한글패치"));
        assert!(wb.refresh_export("auto".into()).await.unwrap().is_none());
        let read = |export: &ExportResult| -> serde_json::Value {
            let overrides = export
                .files
                .iter()
                .find(|path| export.kinds[*path] == ExportKind::Overrides)
                .unwrap();
            assert!(overrides.ends_with("pack 한글패치 덮어쓰기.zip"));
            let mut zip = Archive::open(Path::new(overrides)).unwrap();
            let bytes = zip
                .read("kubejs/assets/pack/lang/ko_kr.json")
                .unwrap()
                .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        };
        assert_eq!(read(&first)["gui.close"], "Close the gate");

        let review = Review::new(&job);
        let fix = |text: &str| {
            let preview = review
                .propose_manual(&[ManualEdit {
                    id: RowId {
                        file: file.into(),
                        key: "gui.close".into(),
                        source_digest: source_digest("Close the gate"),
                    },
                    text: text.into(),
                }])
                .unwrap();
            let rows: Vec<_> = preview
                .changes
                .iter()
                .map(|change| change.id.clone())
                .collect();
            review.commit(&preview, &rows).unwrap();
        };
        // Two rebuilds in a row keep the folder people opened, and its receipt.
        let exports = job.dir.join("exports");
        for text in ["문 닫기", "문을 닫아요"] {
            fix(text);
            let fresh = wb.refresh_export("auto".into()).await.unwrap().unwrap();
            assert_eq!(fresh.directory, first.directory);
            assert_eq!(read(&fresh)["gui.close"], text);
            assert_eq!(fs::read_dir(&exports).unwrap().count(), 1);
            assert_eq!(
                wb.job_locations(&job).export_directory.as_deref(),
                Some(first.directory.as_str())
            );
            let manifest = wb.export_manifest("auto".into()).await.unwrap().unwrap();
            assert_eq!(manifest.files, fresh.files);
            assert!(wb.refresh_export("auto".into()).await.unwrap().is_none());
        }

        // A rebuild that cannot run leaves the last good export in place.
        fix("문을 닫기");
        fs::write(f.pack.join(file), br#"{"gui.open":"Open the door"}"#).unwrap();
        assert!(wb.refresh_export("auto".into()).await.is_err());
        assert!(Path::new(&first.directory).is_dir());
        assert_eq!(
            wb.job_locations(&job).export_directory.as_deref(),
            Some(first.directory.as_str())
        );
        assert!(wb.export_manifest("auto".into()).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn exports_carry_the_instance_name_and_version_in_the_target_language() {
        let f = Fixture::new();
        let wb = f.open();
        fs::write(
            f.pack.join("manifest.json"),
            br#"{"manifestType":"minecraftModpack","name":"FTB Evolution Lite","version":"1.4.0"}"#,
        )
        .unwrap();
        let file = "kubejs/assets/pack/lang/en_us.json";
        fs::create_dir_all(f.pack.join(file).parent().unwrap()).unwrap();
        fs::write(f.pack.join(file), br#"{"gui.book":"Read the book"}"#).unwrap();
        wb.select(f.pack.clone(), false).unwrap();
        for (target, base, overrides, bilingual) in [
            (
                "ko_kr",
                "FTB Evolution Lite 한글패치 1.4.0",
                "덮어쓰기",
                "원문 병기",
            ),
            (
                "ja_jp",
                "FTB Evolution Lite 日本語 1.4.0",
                "上書き",
                "原文併記",
            ),
        ] {
            let job = f.job_in(&wb, target, target);
            wb.bind_job_instance(&job, &wb.selection().unwrap())
                .unwrap();
            job.write_result(&serde_json::json!({
                "job": target,
                "entries": [{"file": file, "key": "gui.book", "source_text": "Read the book",
                    "translated_text": "本を読む", "errors": [], "status": "passed"}],
                "stats": moru_translate::Stats { total_entries: 1, ..Default::default() }
            }))
            .unwrap();
            let export = wb.export_into(&job, &job.dir.join("exports")).unwrap();
            assert_eq!(
                Path::new(&export.directory),
                dunce::simplified(&job.dir.join("exports").join(base))
            );
            let names: BTreeMap<_, _> = export
                .files
                .iter()
                .map(|path| (export.kinds[path], file_name(path)))
                .collect();
            assert_eq!(
                names,
                BTreeMap::from([
                    (ExportKind::Overrides, format!("{base} {overrides}.zip")),
                    (
                        ExportKind::OverridesBilingual,
                        format!("{base} {bilingual} {overrides}.zip")
                    ),
                    (ExportKind::MoruLock, "moru.lock".to_owned()),
                ])
            );
            // The receipt finds the named files again.
            let manifest = wb.export_manifest(target.into()).await.unwrap();
            assert_eq!(manifest.unwrap().files, export.files);
        }
    }

    #[tokio::test]
    async fn automatic_receipts_from_0_1_5_still_resolve_their_fixed_names() {
        let f = Fixture::new();
        let wb = f.open();
        let job = f.job(&wb, "old");
        let folder = job.dir.join("exports/moru-QfhLLu");
        fs::create_dir_all(&folder).unwrap();
        for name in [
            "resource_pack.zip",
            "resource_pack_bilingual.zip",
            "moru.lock",
        ] {
            fs::write(folder.join(name), name).unwrap();
        }
        let notes = Notes::new(&wb, &job).unwrap();
        let grant = serde_json::to_value(DirectoryGrant::capture(&folder).unwrap()).unwrap();
        // 0.1.5 recorded which fixed names exist; older receipts only the folder.
        for present in [serde_json::json!(0b10101), Value::Null] {
            let mut receipt = grant.clone();
            receipt["present"] = present;
            notes.put("auto", receipt).unwrap();
            let manifest = wb.export_manifest("old".into()).await.unwrap().unwrap();
            let kinds: BTreeMap<_, _> = manifest
                .files
                .iter()
                .map(|path| (file_name(path), manifest.kinds[path]))
                .collect();
            assert_eq!(
                kinds,
                BTreeMap::from([
                    ("moru.lock".to_owned(), ExportKind::MoruLock),
                    ("resource_pack.zip".to_owned(), ExportKind::ResourcePack),
                    (
                        "resource_pack_bilingual.zip".to_owned(),
                        ExportKind::ResourcePackBilingual
                    ),
                ])
            );
            assert!(manifest.automatic);
            let shown = wb.job_locations(&job);
            assert_eq!(
                shown.export_directory.as_deref().map(Path::new),
                Some(dunce::simplified(&folder))
            );
            assert!(shown.export_automatic);
        }
        wb.open_export_folder("old".into()).await.unwrap();
        assert_eq!(*lock(&f.shell.opened), [folder]);
    }

    #[tokio::test]
    async fn opening_a_0_1_5_job_rebuilds_its_automatic_export_once_and_leaves_manual_ones() {
        use moru_core::archive::{Archive, NewMember, write_zip};

        let f = Fixture::new();
        let wb = f.open();
        let job = f.job(&wb, "legacy");
        let file = "kubejs/assets/pack/lang/en_us.json";
        fs::create_dir_all(f.pack.join(file).parent().unwrap()).unwrap();
        fs::write(f.pack.join(file), br#"{"gui.book":"Read the book"}"#).unwrap();
        job.write_result(&serde_json::json!({
            "job": "legacy",
            "entries": [{"file": file, "key": "gui.book", "source_text": "Read the book",
                "translated_text": "책 읽기", "errors": [], "status": "passed"}],
            "stats": moru_translate::Stats { total_entries: 1, ..Default::default() }
        }))
        .unwrap();
        // What 0.1.5 left: fixed names, the lock inside each ZIP, no names in the receipt.
        let zip = write_zip(&[
            NewMember {
                name: "kubejs/assets/pack/lang/ko_kr.json",
                data: r#"{"gui.book":"책 읽기"}"#.as_bytes(),
                deflate: false,
            },
            NewMember {
                name: "moru.lock",
                data: b"{}",
                deflate: false,
            },
        ])
        .unwrap();
        let old = job.dir.join("exports/moru-YMCydd");
        fs::create_dir_all(&old).unwrap();
        for name in ["overrides.zip", "overrides_bilingual.zip"] {
            fs::write(old.join(name), &zip).unwrap();
        }
        fs::write(old.join("moru.lock"), b"{}").unwrap();
        let notes = Notes::new(&wb, &job).unwrap();
        let mut receipt = serde_json::to_value(DirectoryGrant::capture(&old).unwrap()).unwrap();
        receipt["present"] = serde_json::json!(0b11010);
        notes.put("auto", receipt).unwrap();
        // A folder the person exported to is never rebuilt or removed.
        let picked = f.data.join("exports/moru-manual");
        fs::create_dir(&picked).unwrap();
        fs::write(picked.join("overrides.zip"), &zip).unwrap();
        notes
            .put("manual", DirectoryGrant::capture(&picked).unwrap())
            .unwrap();

        let fresh = wb.refresh_export("legacy".into()).await.unwrap().unwrap();
        assert_eq!(
            Path::new(&fresh.directory),
            dunce::simplified(&job.dir.join("exports/pack 한글패치"))
        );
        let names: BTreeMap<_, _> = fresh
            .files
            .iter()
            .map(|path| (file_name(path), fresh.kinds[path]))
            .collect();
        assert_eq!(
            names,
            BTreeMap::from([
                ("moru.lock".to_owned(), ExportKind::MoruLock),
                (
                    "pack 한글패치 덮어쓰기.zip".to_owned(),
                    ExportKind::Overrides
                ),
                (
                    "pack 한글패치 원문 병기 덮어쓰기.zip".to_owned(),
                    ExportKind::OverridesBilingual
                ),
            ])
        );
        for path in fresh.files.iter().filter(|path| path.ends_with(".zip")) {
            let members = Archive::open(Path::new(path)).unwrap().names();
            assert!(!members.iter().any(|name| name.ends_with("moru.lock")));
        }
        assert!(!old.exists());
        let manifest = wb.export_manifest("legacy".into()).await.unwrap().unwrap();
        assert_eq!(manifest.files, fresh.files);
        assert_eq!(fs::read(picked.join("overrides.zip")).unwrap(), zip);
        // The receipt is current now: opening the job again rebuilds nothing.
        assert!(wb.refresh_export("legacy".into()).await.unwrap().is_none());
    }

    fn file_name(path: &str) -> String {
        Path::new(path)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    }
}
