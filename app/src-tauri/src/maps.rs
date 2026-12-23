//! Minecraft maps: a world folder, or the zip a map is shared as, goes
//! through the same jobs as a modpack and comes out as a translated copy.

use std::path::Path;

use moru_cli::desktop_inputs::{directory, source};
use moru_core::world::{self, Left};
use moru_runtime::{MapExport, PackName};
use moru_translate::JobDir;
use moru_translate::review::Withheld;
use serde::Serialize;

use crate::locations::{DirectoryGrant, InstanceMetadata, NAME_UNITS, label, thumbnail};
use crate::{Environment, FolderPurpose, ToolPickKind, Workbench, blocking, path_text};

mod shared;

pub use shared::SharedMap;
pub(crate) use shared::{Kept as KeptPatch, keep_shared, kept_of};

/// A translated copy of a job's map.
#[derive(Debug, Serialize)]
pub struct MapCopy {
    /// The folder that opens: the copy itself, or the one its zip is in.
    pub(crate) directory: String,
    pub(crate) path: String,
    pub(crate) zip: bool,
    /// Texts that differ from the map's, each counted once.
    translated: usize,
    /// Rows the copy goes without, to fix in review.
    withheld: Withheld,
    /// Texts the map keeps whatever is translated.
    left: Vec<Left>,
    open_error: Option<String>,
}

/// A map as the launcher list and the start row show a pack; `None` when
/// `path` is no single map.
pub(crate) fn metadata(path: &Path) -> Option<InstanceMetadata> {
    let cover = world::cover(path)?;
    Some(InstanceMetadata {
        name: label(&cover.name, NAME_UNITS),
        minecraft_version: cover.release,
        icon: cover.icon.and_then(thumbnail),
        map: true,
        ..InstanceMetadata::default()
    })
}

/// What the map at `path` is called by its maker, and its own release when
/// that is part of the name. Never its folder's name, which is the person's.
pub(crate) fn title(path: &Path) -> Option<PackName> {
    let cover = world::cover(path)?;
    let title = label(&cover.title?, NAME_UNITS)?;
    let release = title.rsplit_once(' ').and_then(|(name, last)| {
        let number = last.trim_matches(['(', ')', '[', ']']);
        let number = number.strip_prefix(['v', 'V']).unwrap_or(number);
        let dotted = number.contains('.')
            && number
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
        // Many are called after the game version they are for.
        let games = cover
            .release
            .as_deref()
            .is_some_and(|release| release == number || release.starts_with(&format!("{number}.")));
        let name = name.trim_end_matches([' ', '-', '–', '|']);
        (dotted && !games && !name.is_empty()).then(|| (name.to_owned(), number.to_owned()))
    });
    Some(match release {
        Some((name, version)) => PackName {
            name,
            version: Some(version),
        },
        None => PackName {
            name: title,
            version: None,
        },
    })
}

impl Workbench {
    /// What moru.gg lists the job's map under: what the person called it,
    /// else what its maker did.
    pub(crate) fn map_name(&self, job: &JobDir) -> Option<PackName> {
        let made = title(Path::new(&job.record.modpack));
        match self.given_name(job) {
            Some(name) => Some(PackName {
                name,
                version: made.and_then(|made| made.version),
            }),
            None => made,
        }
    }

    /// The one of a dialog's titles in the person's language: Korean,
    /// English, Japanese, Chinese.
    fn title(&self, [ko, en, ja, zh]: [&'static str; 4]) -> &'static str {
        match self.settings().ui_locale.as_str() {
            "en" => en,
            "ja" => ja,
            "zh-CN" => zh,
            _ => ko,
        }
    }

    /// Pick a map for the next job: its world folder, or its zip.
    pub async fn choose_map(&self, zip: bool) -> Result<Option<String>, String> {
        let picked = if zip {
            let title = self.title([
                "번역할 맵 ZIP 선택",
                "Choose a map ZIP",
                "マップの ZIP を選択",
                "选择地图 ZIP",
            ]);
            self.pick_tool(ToolPickKind::MapZip, title.into()).await?
        } else {
            self.pick(FolderPurpose::Map(self.title([
                "번역할 맵의 월드 폴더 선택",
                "Choose a map's world folder",
                "マップのワールドフォルダーを選択",
                "选择地图的世界文件夹",
            ])))
            .await?
        };
        let Some(path) = picked else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let path = source(&path)?;
            if !world::holds_save(&path)? {
                return Err("world-invalid: There is no Minecraft Java world here.".into());
            }
            if let Environment::Portable { fixture, .. } = &this.0.environment
                && !path.starts_with(fixture)
            {
                return Err("The QA host can only open its configured fixture.".into());
            }
            this.select(path, false).map(Some)
        })
        .await
    }

    /// Save a translated copy of the job's map into a folder the person
    /// picks: a world folder of its own, or a zip to share.
    pub async fn export_map(&self, id: String, zip: bool) -> Result<Option<MapCopy>, String> {
        let lease = self.lease(&id, None)?;
        let job = self.fetch_job(id).await?;
        if !job.record.options.map {
            return Err("This job does not translate a map.".into());
        }
        let purpose = FolderPurpose::MapCopy(self.title([
            "번역한 맵을 저장할 폴더 선택",
            "Choose where to save the translated map",
            "翻訳したマップの保存先を選択",
            "选择译后地图的保存位置",
        ]));
        let Some(out) = self.pick(purpose).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            // A desktop moved to another drive is a link to the person's folder.
            let out = directory(&out.canonicalize().map_err(crate::detail)?)?;
            if this.0.environment.portable() && out != this.0.data.join("exports") {
                return Err(
                    "The QA host may export only under its disposable data directory.".into(),
                );
            }
            let (mut copy, kept) = this.copy_map(&job, &out, zip)?;
            copy.open_error = kept
                .and_then(|folder| this.0.shell.open_directory(folder.checked()?))
                .err();
            Ok(Some(copy))
        })
        .await
    }

    /// Write a translated copy of the job's map beside the map, where the
    /// game or the person looks for it.
    pub(crate) fn copy_map_beside(&self, job: &JobDir) -> Result<MapCopy, String> {
        let map = Path::new(&job.record.modpack);
        let out = map.parent().ok_or("The map is in no folder.")?;
        let (mut copy, kept) = self.copy_map(job, out, map.is_file())?;
        copy.open_error = kept.err();
        Ok(copy)
    }

    /// Write the copy into `out` under a free name, and keep its folder with
    /// the job.
    fn copy_map(
        &self,
        job: &JobDir,
        out: &Path,
        zip: bool,
    ) -> Result<(MapCopy, Result<DirectoryGrant, String>), String> {
        let picked = DirectoryGrant::capture(out)?;
        self.check_job_source(job)?;
        let name = self.export_name(job);
        let path = moru_runtime::map_copy_path(&job.record.target, &name, picked.checked()?, zip);
        let MapExport {
            path,
            translated,
            withheld,
            left,
            ..
        } = moru_runtime::export_map(job, &path, &|file| self.placed(job, file))?;
        // The copy is there whatever happens to its folder from here on.
        let folder = if zip { out } else { &path };
        let copy = MapCopy {
            directory: path_text(dunce::simplified(folder)),
            path: path_text(dunce::simplified(&path)),
            zip,
            translated,
            withheld,
            left,
            open_error: None,
        };
        Ok((copy, self.keep_map_copy(job, folder)))
    }
}
