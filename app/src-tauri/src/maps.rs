//! Minecraft maps: a world folder, or the zip a map is shared as, goes
//! through the same jobs as a modpack and comes out as a translated copy.

use std::path::{Path, PathBuf};

use moru_cli::desktop_inputs::directory;
use moru_core::world::{self, Left, MapSource};
use moru_runtime::pictures::FontShelf;
use moru_runtime::{MapExport, MapPackExport, PackName};
use moru_translate::JobDir;
use moru_translate::review::Withheld;
use serde::Serialize;
use uuid::Uuid;

use crate::locations::{DirectoryGrant, InstanceMetadata, NAME_UNITS, label, thumbnail};
use crate::{Environment, FolderPurpose, Selection, ToolPickKind, Workbench, blocking, path_text};

mod pictures;
mod shared;

pub(crate) use pictures::Kept as KeptGallery;
pub use pictures::MapPicture;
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
    /// Pictures with their words translated.
    pub(crate) pictures: usize,
    /// Rows the copy goes without, to fix in review.
    withheld: Withheld,
    /// Texts the map keeps whatever is translated.
    left: Vec<Left>,
    open_error: Option<String>,
}

/// A resource pack with the lines of a job's map that need no copy of it.
#[derive(Debug, Serialize)]
pub struct MapPack {
    /// The folder it is in, which opens.
    pub(crate) directory: String,
    pub(crate) path: String,
    /// How many of those lines are translated with it.
    translated: usize,
    /// How many there are.
    of: usize,
    /// Those it goes without, to fix in review.
    withheld: Withheld,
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
    pub(crate) fn title(&self, [ko, en, ja, zh]: [&'static str; 4]) -> &'static str {
        match self.settings().ui_locale.as_str() {
            "en" => en,
            "ja" => ja,
            "zh-CN" => zh,
            _ => ko,
        }
    }

    pub(crate) async fn pick_zip(&self) -> Result<Option<PathBuf>, String> {
        let title = self.title([
            "모드팩이나 맵의 ZIP 선택",
            "Choose the ZIP of a modpack or a map",
            "Modpack かマップの ZIP を選択",
            "选择整合包或地图的 ZIP",
        ]);
        self.pick_tool(ToolPickKind::Zip, title.into()).await
    }

    /// Pick a map for the next job by its world folder, or a map or a modpack
    /// that is one file.
    pub async fn choose_map(&self, zip: bool) -> Result<Option<String>, String> {
        let picked = match zip {
            true => self.pick_zip().await?,
            false => self.pick(FolderPurpose::Map).await?,
        };
        let Some(path) = picked else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || this.open_path(&path).map(Some)).await
    }

    /// Pick the resource pack the open map is played with, for one that came
    /// apart from the map: its zip or its folder. It is used instead of what
    /// the map has itself.
    pub async fn choose_map_pack(&self, zip: bool) -> Result<Option<world::MapPack>, String> {
        let selection = self.selection()?;
        if !selection.metadata.map {
            return Err("Only a map is translated with a resource pack.".into());
        }
        let Some(path) = self.pick_map_pack(zip).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || this.use_map_pack(&selection, &path)).await
    }

    /// Ask for a map's resource pack, its zip or its folder.
    pub(crate) async fn pick_map_pack(&self, zip: bool) -> Result<Option<PathBuf>, String> {
        if !zip {
            return self.pick(FolderPurpose::ResourcePack).await;
        }
        let title = self.title([
            "맵의 리소스팩 ZIP 선택",
            "Choose the ZIP of the map's resource pack",
            "マップのリソースパックの ZIP を選択",
            "选择地图资源包的 ZIP",
        ]);
        self.pick_tool(ToolPickKind::Zip, title.into()).await
    }

    /// Use what was let go over the window as the open map's resource pack.
    /// `None` when it is something else, which can still be opened.
    pub async fn choose_dropped_map_pack(
        &self,
        token: Uuid,
    ) -> Result<Option<world::MapPack>, String> {
        let selection = self.selection()?;
        let Some(path) = self.last_dropped(token).filter(|_| selection.metadata.map) else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let map = world::holds_save(&path).unwrap_or(true);
            if map || world::check_pack(&path).is_err() {
                return Ok(None);
            }
            let pack = this.use_map_pack(&selection, &path)?;
            this.forget_dropped(token);
            Ok(pack)
        })
        .await
    }

    /// Go back to the resource pack the open map has itself.
    pub async fn clear_map_pack(&self) -> Result<(), String> {
        let map = self.selection()?.path;
        self.keep_map_pack(&map, None)
    }

    fn use_map_pack(&self, map: &Selection, pack: &Path) -> Result<Option<world::MapPack>, String> {
        let pack = self.map_pack_at(pack)?;
        let source = MapSource {
            save: &map.path,
            pack: Some(&pack),
        };
        let told = world::map_pack(source)?;
        self.keep_map_pack(&map.path, Some(pack))?;
        Ok(told)
    }

    /// The resource pack at `path`, where it really is.
    pub(crate) fn map_pack_at(&self, path: &Path) -> Result<PathBuf, String> {
        let path = path.canonicalize().map_err(crate::detail)?;
        if let Environment::Portable { fixture, .. } = &self.0.environment
            && !path.starts_with(fixture)
        {
            return Err("The QA host can only open its configured fixture.".into());
        }
        world::check_pack(&path)?;
        Ok(path)
    }

    fn keep_map_pack(&self, map: &Path, pack: Option<PathBuf>) -> Result<(), String> {
        let mut selected = crate::lock(&self.0.selected);
        let selected = selected.as_mut().filter(|open| open.path == map);
        selected.ok_or("The selected map changed.")?.map_pack = pack;
        *crate::lock(&self.0.scanned) = None;
        Ok(())
    }

    /// Save a translated copy of the job's map into a folder the person
    /// picks: a world folder of its own, or a zip to share.
    pub async fn export_map(&self, id: String, zip: bool) -> Result<Option<MapCopy>, String> {
        let lease = self.lease_for_change(&id, None).await?;
        let job = self.map_job(id).await?;
        let Some(out) = self.pick(FolderPurpose::MapCopy).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            let out = this.export_folder(&out)?;
            let (mut copy, kept) = this.copy_map(&job, &out, zip)?;
            copy.open_error = kept
                .and_then(|folder| this.0.shell.open_directory(folder.checked()?))
                .err();
            Ok(Some(copy))
        })
        .await
    }

    /// Save the lines of the job's map that a resource pack alone translates
    /// as one, into a folder the person picks. The map stays as it is.
    pub async fn export_map_pack(&self, id: String) -> Result<Option<MapPack>, String> {
        let lease = self.lease_for_change(&id, None).await?;
        let job = self.map_job(id).await?;
        let Some(out) = self.pick(FolderPurpose::MapPack).await? else {
            return Ok(None);
        };
        let this = self.clone();
        blocking(move || {
            let _lease = lease;
            let picked = DirectoryGrant::capture(&this.export_folder(&out)?)?;
            let mut pack = this.pack_map(&job, &picked)?;
            pack.open_error = picked
                .checked()
                .and_then(|folder| this.0.shell.open_directory(folder))
                .err();
            Ok(Some(pack))
        })
        .await
    }

    /// Write the resource pack of the job's map beside the map.
    pub(crate) fn pack_map_beside(&self, job: &JobDir) -> Result<MapPack, String> {
        let map = Path::new(&job.record.modpack);
        let out = map.parent().ok_or("The map is in no folder.")?;
        self.pack_map(job, &DirectoryGrant::capture(out)?)
    }

    fn pack_map(&self, job: &JobDir, folder: &DirectoryGrant) -> Result<MapPack, String> {
        self.check_job_source(job)?;
        let name = self.export_name(job);
        let folder = folder.checked()?;
        let path = moru_runtime::map_pack_path(&job.record.target, &name, folder);
        let MapPackExport {
            path,
            translated,
            of,
            withheld,
        } = moru_runtime::export_map_pack(job, &path)?;
        Ok(MapPack {
            directory: path_text(dunce::simplified(folder)),
            path: path_text(dunce::simplified(&path)),
            translated,
            of,
            withheld,
            open_error: None,
        })
    }

    async fn map_job(&self, id: String) -> Result<JobDir, String> {
        let job = self.fetch_job(id).await?;
        if !job.record.options.map {
            return Err("This job does not translate a map.".into());
        }
        Ok(job)
    }

    /// The folder a person picked for an export.
    fn export_folder(&self, out: &Path) -> Result<PathBuf, String> {
        // A desktop moved to another drive is a link to the person's folder.
        let out = directory(&out.canonicalize().map_err(crate::detail)?)?;
        if self.0.environment.portable() && out != self.0.data.join("exports") {
            return Err("The QA host may export only under its disposable data directory.".into());
        }
        Ok(out)
    }

    /// Fonts for the words in a map's pictures.
    pub(crate) fn fonts(&self) -> FontShelf<'_> {
        FontShelf {
            data: &self.0.data,
            offline: self.0.environment.portable(),
        }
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
            pictures,
            withheld,
            left,
            ..
        } = moru_runtime::export_map(job, self.fonts(), &path, &|file| self.placed(job, file))?;
        // The copy is there whatever happens to its folder from here on.
        let folder = if zip { out } else { &path };
        let copy = MapCopy {
            directory: path_text(dunce::simplified(folder)),
            path: path_text(dunce::simplified(&path)),
            zip,
            translated,
            pictures,
            withheld,
            left,
            open_error: None,
        };
        Ok((copy, self.keep_map_copy(job, folder)))
    }
}
