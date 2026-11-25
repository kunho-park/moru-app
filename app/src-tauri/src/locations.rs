//! Filesystem capabilities belong to the native picker, never to a path in IPC or job.json.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use moru_cli::desktop_inputs::{directory, regular_file, save_path};
use moru_translate::{JobDir, job::CHECKPOINT_FILE};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{
    Environment, ExportResult, Job, Selection, ToolPickKind, Workbench, blocking, detail,
    launchers::DirectoryIdentity, lock, write_json,
};

const REVOKED: &str = "The folder moved or was replaced. Choose the original folder again.";
const NOTE_LIMIT: usize = 64 * 1024;
const META_LIMIT: usize = 4 * 1024 * 1024;
const ICON_LIMIT: usize = 1024 * 1024;
const LOG_TAIL: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DirectoryGrant {
    path: PathBuf,
    identity: DirectoryIdentity,
}

impl DirectoryGrant {
    pub(crate) fn capture(path: &Path) -> Result<Self, String> {
        let path = directory(path)?;
        let metadata = path.symlink_metadata().map_err(detail)?;
        let identity = DirectoryIdentity::read(&path, &metadata).ok_or(REVOKED)?;
        Ok(Self { path, identity })
    }

    pub(crate) fn checked(&self) -> Result<&Path, String> {
        if Self::capture(&self.path)? != *self {
            return Err(REVOKED.into());
        }
        Ok(&self.path)
    }

    pub(crate) fn metadata(&self) -> InstanceMetadata {
        let Ok(path) = self.checked() else {
            return InstanceMetadata::default();
        };
        let facts = instance_metadata(path);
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

fn label(value: &str) -> Option<&str> {
    let s = value.trim();
    (!s.is_empty()
        && s.len() <= 320
        && s.chars().count() <= 80
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then_some(s)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstanceMetadata {
    pub name: Option<String>,
    pub version: Option<String>,
    pub minecraft_version: Option<String>,
    pub loader: Option<String>,
    pub icon: Option<String>,
}

fn icon(path: &Path) -> Option<String> {
    let bytes = bounded(path, ICON_LIMIT).ok()?;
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

// Project only useful fields; ignore potentially enormous installedAddons/files arrays.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PackFacts {
    name: Value,
    version: Value,
    version_id: Value,
    game_version: Value,
    mc_version: Value,
    base_mod_loader: Value,
    mod_loader: Value,
    installed_modpack: Value,
    manifest: Value,
    minecraft: Value,
    dependencies: Value,
    components: Vec<Value>,
}

fn text(v: &Value) -> Option<String> {
    v.as_str().and_then(label).map(str::to_owned)
}

fn instance_metadata(root: &Path) -> InstanceMetadata {
    let mut out = InstanceMetadata::default();
    for file in [
        "minecraftinstance.json",
        "instance.json",
        "manifest.json",
        "modrinth.index.json",
        "mmc-pack.json",
    ] {
        let Ok(bytes) = bounded(&root.join(file), META_LIMIT) else {
            continue;
        };
        let Ok(f) = serde_json::from_slice::<PackFacts>(&bytes) else {
            continue;
        };
        out.name = out
            .name
            .or_else(|| text(&f.name))
            .or_else(|| text(&f.manifest["name"]))
            .or_else(|| text(&f.installed_modpack["name"]));
        out.version = out
            .version
            .or_else(|| text(&f.manifest["version"]))
            .or_else(|| text(&f.installed_modpack["version"]))
            .or_else(|| text(&f.version_id))
            .or_else(|| text(&f.version))
            .or_else(|| text(&f.version["name"]));
        out.minecraft_version = out
            .minecraft_version
            .or_else(|| text(&f.game_version))
            .or_else(|| text(&f.mc_version))
            .or_else(|| text(&f.base_mod_loader["minecraftVersion"]))
            .or_else(|| text(&f.minecraft["version"]))
            .or_else(|| text(&f.dependencies["minecraft"]));
        out.loader = out
            .loader
            .or_else(|| text(&f.base_mod_loader["name"]))
            .or_else(|| text(&f.mod_loader))
            .or_else(|| text(&f.mod_loader["name"]))
            .or_else(|| {
                f.minecraft["modLoaders"]
                    .as_array()?
                    .iter()
                    .find_map(|m| text(&m["id"]))
            });
        for (key, name) in [
            ("fabric-loader", "Fabric"),
            ("neoforge", "NeoForge"),
            ("forge", "Forge"),
            ("quilt-loader", "Quilt"),
        ] {
            if out.loader.is_none()
                && let Some(v) = text(&f.dependencies[key])
            {
                out.loader = Some(format!("{name} {v}"));
            }
        }
        for c in f.components {
            let Some(v) = text(&c["version"]) else {
                continue;
            };
            let loader = match c["uid"].as_str() {
                Some("net.minecraft") => {
                    out.minecraft_version.get_or_insert(v);
                    continue;
                }
                Some("net.minecraftforge") => "Forge",
                Some("net.neoforged") => "NeoForge",
                Some("net.fabricmc.fabric-loader") => "Fabric",
                Some("org.quiltmc.quilt-loader") => "Quilt",
                _ => continue,
            };
            out.loader.get_or_insert_with(|| format!("{loader} {v}"));
        }
    }
    if out.name.is_none()
        && let Ok(bytes) = bounded(&root.join("instance.cfg"), 64 * 1024)
        && let Ok(cfg) = std::str::from_utf8(&bytes)
    {
        out.name = cfg
            .lines()
            .find_map(|l| l.strip_prefix("name=").and_then(label))
            .map(str::to_owned);
    }
    out.name = out
        .name
        .or_else(|| label(root.file_name()?.to_str()?).map(str::to_owned));
    out.icon = ["icon.png", "pack.png"]
        .iter()
        .find_map(|file| icon(&root.join(file)));
    out
}

#[derive(Default)]
pub(crate) struct Presentation {
    pub(crate) display_name: Option<String>,
    pub(crate) instance: Option<InstanceMetadata>,
    pub(crate) export_directory: Option<String>,
    pub(crate) can_open_instance: bool,
}

// Separate from importable job journals. Bind every note to this job's id, creation time,
// canonical location and directory identity; copying a job or a receipt grants nothing.
struct Notes {
    dir: PathBuf,
    key: String,
}
#[derive(Deserialize, Serialize)]
struct Note<T> {
    job: String,
    value: T,
}

impl Notes {
    fn new(wb: &Workbench, job: &JobDir) -> Result<Self, String> {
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
    fn get<T: DeserializeOwned>(&self, kind: &str) -> Result<Option<T>, String> {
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
    fn put(&self, kind: &str, value: impl Serialize) -> Result<(), String> {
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
}

const AUTO_FILES: [&str; 5] = [
    "resource_pack.zip",
    "overrides.zip",
    "resource_pack_bilingual.zip",
    "overrides_bilingual.zip",
    "moru.lock",
];

#[derive(Serialize, Deserialize)]
struct AutoExportReceipt {
    #[serde(flatten)]
    grant: DirectoryGrant,
    present: Option<u8>,
}

fn auto_mask(paths: &[PathBuf]) -> Result<u8, String> {
    let mut mask = 0;
    for path in paths {
        let i = AUTO_FILES
            .iter()
            .position(|name| Some(*name) == path.file_name().and_then(|n| n.to_str()))
            .ok_or("Unexpected automatic export file.")?;
        mask |= 1 << i;
    }
    Ok(mask)
}

fn export_result(grant: &DirectoryGrant, paths: Vec<PathBuf>) -> Result<ExportResult, String> {
    let mut sizes = BTreeMap::new();
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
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
        files.push(name);
    }
    let directory = dunce::simplified(grant.checked()?)
        .to_str()
        .ok_or("Non-Unicode export directory.")?
        .to_owned();
    Ok(ExportResult {
        directory,
        files,
        sizes,
        open_error: None,
    })
}

#[derive(Deserialize, Serialize)]
struct Instance {
    grant: DirectoryGrant,
    metadata: InstanceMetadata,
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
        if let Environment::Portable { fixture, .. } = &self.0.environment
            && path != fixture
            && !self.portable_launcher_instance(path)
        {
            return Err(REVOKED.into());
        }
        Ok(())
    }

    fn instance_for(&self, job: &JobDir, notes: &Notes) -> Result<Instance, String> {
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
        let mut paths = Vec::with_capacity(AUTO_FILES.len());
        for (index, name) in AUTO_FILES.iter().enumerate() {
            // Old receipts stored just the directory identity. Probe only the five fixed names.
            if receipt.present.is_some_and(|mask| mask & (1 << index) == 0) {
                continue;
            }
            let path = root.join(name);
            match path.symlink_metadata() {
                Err(e) if receipt.present.is_none() && e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(detail(e)),
                Ok(_) => paths.push(path),
            }
        }
        let mask = auto_mask(&paths)?;
        if mask & 0b11 == 0 || mask & 0b10000 == 0 || mask & 3 != (mask >> 2) & 3 {
            return Err("Incomplete automatic export.".into());
        }
        export_result(&receipt.grant, paths)
    }

    pub(crate) fn finish_export(
        &self,
        job: &JobDir,
        picked: &DirectoryGrant,
        paths: Vec<PathBuf>,
        manual: bool,
    ) -> Result<ExportResult, String> {
        let parent = picked.checked()?;
        let target = paths
            .first()
            .and_then(|p| p.parent())
            .ok_or("No files were exported.")?;
        let grant = DirectoryGrant::capture(target)?;
        if grant.path.parent() != Some(parent) {
            return Err("Invalid export directory.".into());
        }
        self.check_export(job, &grant, manual)?;
        let mask = if manual {
            None
        } else {
            Some(auto_mask(&paths)?)
        };
        let mut result = export_result(&grant, paths)?;
        let notes = Notes::new(self, job)?;
        if manual {
            notes.put("manual", &grant)?;
            // A launch failure does not undo a committed export. Never resolve a
            // previous receipt or dispatch a path supplied by the renderer.
            result.open_error = picked
                .checked()
                .and_then(|_| grant.checked())
                .and_then(|path| self.0.shell.open_directory(path))
                .err();
        } else {
            notes.put(
                "auto",
                AutoExportReceipt {
                    grant,
                    present: mask,
                },
            )?;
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
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|s| s.starts_with("moru-"))
            || (!manual && path.parent() != Some(job.dir.join("exports").as_path()))
            || (manual
                && (path.starts_with(&job.record.modpack)
                    || self.0.environment.portable()
                        && path.parent() != Some(self.0.data.join("exports").as_path())))
        {
            return Err("Invalid export location.".into());
        }
        Ok(())
    }

    fn export_for(&self, job: &JobDir, notes: &Notes) -> Result<DirectoryGrant, String> {
        let (grant, manual) = match notes.get::<DirectoryGrant>("manual")? {
            Some(grant) => (grant, true),
            None => (
                notes
                    .get::<DirectoryGrant>("auto")?
                    .ok_or("No exported folder is available for this job.")?,
                false,
            ),
        };
        self.check_export(job, &grant, manual)?;
        Ok(grant)
    }

    pub(crate) fn job_locations(&self, job: &JobDir) -> Presentation {
        let Ok(notes) = Notes::new(self, job) else {
            return Presentation::default();
        };
        let instance = self.instance_for(job, &notes).ok().map(|i| i.metadata);
        Presentation {
            display_name: notes
                .get::<String>("name")
                .ok()
                .flatten()
                .filter(|name| label(name).is_some()),
            export_directory: self
                .export_for(job, &notes)
                .ok()
                .and_then(|g| dunce::simplified(&g.path).to_str().map(str::to_owned)),
            can_open_instance: instance.is_some(),
            instance,
        }
    }

    pub async fn open_export_folder(&self, id: String) -> Result<(), String> {
        let wb = self.clone();
        blocking(move || {
            let job = wb.open_job(&id)?;
            let grant = wb.export_for(&job, &Notes::new(&wb, &job)?)?;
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
            wb.0.shell.open_directory(grant.checked()?)
        })
        .await
    }

    pub async fn rename_job(&self, id: String, name: String) -> Result<Job, String> {
        let wb = self.clone();
        blocking(move || {
            let name = label(&name).ok_or("Enter a job name of 1–80 characters.")?;
            let job = wb.open_job(&id)?;
            Notes::new(&wb, &job)?.put("name", name)?;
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
    use crate::{FolderPurpose, Shell};
    use moru_translate::{JobRecord, JobState};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Picker {
        folder: Mutex<Option<PathBuf>>,
        save: Mutex<Option<PathBuf>>,
        opened: Mutex<Vec<PathBuf>>,
        open_failure: Mutex<Option<String>>,
    }
    impl Shell for Picker {
        fn pick_folder(&self, _: FolderPurpose) -> Result<Option<PathBuf>, String> {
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
            JobDir::create(
                &wb.jobs_dir(),
                JobRecord {
                    id: id.into(),
                    modpack: self.pack.to_str().unwrap().into(),
                    source: "en_us".into(),
                    target: "ko_kr".into(),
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
        let auto_files = vec![auto_file, auto_bilingual, auto_lock.clone()];
        wb.finish_export(
            &job,
            &DirectoryGrant::capture(&auto).unwrap(),
            auto_files.clone(),
            false,
        )
        .unwrap();
        assert!(lock(&f.shell.opened).is_empty());
        wb.open_export_folder("one".into()).await.unwrap();

        let target = out.join("moru-exported");
        fs::create_dir(&target).unwrap();
        let archive = target.join("resource_pack.zip");
        fs::write(&archive, b"actual bytes").unwrap();
        let result = wb
            .finish_export(&job, &root, vec![archive.clone()], true)
            .unwrap();
        assert_eq!(
            result.directory,
            dunce::simplified(&target).to_str().unwrap()
        );
        let visible = dunce::simplified(&archive).to_str().unwrap();
        assert_eq!(result.files, [visible]);
        assert_eq!(result.sizes[visible], 12);
        assert!(result.open_error.is_none());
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
            wb.finish_export(&job, &root, vec![out.join("missing")], true)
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
        assert_eq!(
            manifest.sizes[dunce::simplified(&auto_lock).to_str().unwrap()],
            4
        );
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
        fs::write(f.pack.join("manifest.json"), br#"{"name":"Local Pack","version":"2.0","minecraft":{"version":"1.21","modLoaders":[{"id":"neoforge-21"}]}}"#).unwrap();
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
        assert!(
            wb.rename_job("history".into(), "\u{202e}name".into())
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
        fs::write(&outside, b"{\"name\":\"Never read\"}").unwrap();
        std::os::unix::fs::symlink(&outside, f.pack.join("manifest.json")).unwrap();
        fs::hard_link(&outside, f.pack.join("instance.json")).unwrap();
        assert_eq!(instance_metadata(&f.pack).name.as_deref(), Some("pack"));
        let alias = f._tmp.path().join("alias");
        std::os::unix::fs::symlink(&f.pack, &alias).unwrap();
        assert!(DirectoryGrant::capture(&alias).is_err());
    }
}
