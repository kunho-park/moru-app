//! Launcher discovery reads directories and each instance's own bounded launcher
//! metadata, cached per instance. The renderer selects an ID from the current
//! catalogue; it cannot pass a path to the pack scanner.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moru_cli::desktop_inputs::{directory, regular_file};
use moru_core::golden::is_link;
use ring::digest::{Context, SHA256, SHA256_OUTPUT_LEN};
use serde::{Deserialize, Serialize};

use crate::locations::identity::GAME_DIRS;
use crate::locations::{MetadataStamp, instance_metadata, metadata_stamp};
use crate::{
    Environment, FolderPurpose, InstanceMetadata, Workbench, blocking, detail, lock, read_json,
    write_json,
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum LauncherId {
    Curseforge,
    Modrinth,
    Prism,
    Multimc,
}

impl LauncherId {
    const ALL: [Self; 4] = [Self::Curseforge, Self::Modrinth, Self::Prism, Self::Multimc];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Curseforge => "curseforge",
            Self::Modrinth => "modrinth",
            Self::Prism => "prism",
            Self::Multimc => "multimc",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Curseforge => "CurseForge",
            Self::Modrinth => "Modrinth",
            Self::Prism => "Prism Launcher",
            Self::Multimc => "MultiMC",
        }
    }

    fn game_subdirs(self) -> &'static [&'static str] {
        match self {
            Self::Prism | Self::Multimc => &GAME_DIRS,
            Self::Curseforge | Self::Modrinth => &[],
        }
    }
}

#[derive(Serialize)]
pub struct LauncherList {
    pub roots: Vec<LauncherRoot>,
    pub instances: Vec<LauncherInstance>,
}

#[derive(Serialize)]
pub struct LauncherRoot {
    pub launcher: LauncherId,
    pub path: Option<String>,
    pub custom: bool,
    /// Why a folder that is there, or that the person chose, lists nothing.
    pub problem: Option<String>,
}

#[derive(Serialize)]
pub struct LauncherInstance {
    pub id: String,
    pub launcher: LauncherId,
    pub name: String,
    pub path: String,
    pub version: Option<String>,
    pub minecraft_version: Option<String>,
    pub loader: Option<String>,
    pub icon: Option<String>,
    /// When the game last wrote its log there.
    pub played_ms: Option<u64>,
}

type Token = [u8; SHA256_OUTPUT_LEN];

/// Launcher metadata of the instances the last listing found, with the stamp
/// it was read under, so an unchanged instance is never read twice.
#[derive(Default)]
pub(crate) struct MetadataCache(HashMap<Token, (MetadataStamp, InstanceMetadata)>);

impl MetadataCache {
    fn facts(&mut self, token: Token, home: &Path) -> &InstanceMetadata {
        // Stamp first: a file that changes during the read is read again next time.
        let stamp = metadata_stamp(home);
        if self.0.get(&token).is_none_or(|(seen, _)| *seen != stamp) {
            self.0.insert(token, (stamp, instance_metadata(home)));
        }
        &self.0[&token].1
    }
}

const ROOTS_FILE: &str = "launcher-roots.json";
const STALE_INSTANCE: &str =
    "The launcher instance is no longer available. Refresh the list and choose it again.";
type Overrides = BTreeMap<LauncherId, PathBuf>;
type DefaultRoots = [Vec<PathBuf>; LauncherId::ALL.len()];

impl Workbench {
    pub async fn list_launchers(&self) -> Result<LauncherList, String> {
        let this = self.clone();
        blocking(move || {
            let mut cache = lock(&this.0.launcher_gate);
            Ok(Catalog::new(&this.0.environment, &this.launcher_overrides()?).list(&mut cache))
        })
        .await
    }

    pub async fn choose_launcher_root(
        &self,
        launcher: LauncherId,
        reset: bool,
    ) -> Result<LauncherList, String> {
        let picked = if reset {
            None
        } else {
            let Some(path) = self.pick(FolderPurpose::LauncherRoot(launcher)).await? else {
                return self.list_launchers().await;
            };
            Some(path)
        };
        let this = self.clone();
        blocking(move || {
            let mut cache = lock(&this.0.launcher_gate);
            let mut overrides = this.launcher_overrides()?;
            let changed = if let Some(path) = picked {
                let path =
                    checked_root(portable_fixture(&this.0.environment), launcher, true, &path)?;
                if overrides.get(&launcher) == Some(&path) {
                    false
                } else {
                    overrides.insert(launcher, path);
                    true
                }
            } else {
                overrides.remove(&launcher).is_some()
            };
            if changed {
                write_json(&this.0.data.join(ROOTS_FILE), &overrides)?;
            }
            Ok(Catalog::new(&this.0.environment, &overrides).list(&mut cache))
        })
        .await
    }

    pub async fn select_launcher_instance(&self, id: String) -> Result<String, String> {
        // A base64url SHA-256 digest has 43 characters. Never use the ID to
        // construct a path, including when a stale or malformed ID is passed.
        if id.len() != 43 {
            return Err(STALE_INSTANCE.into());
        }
        let mut token = [0; SHA256_OUTPUT_LEN + 1];
        if URL_SAFE_NO_PAD.decode_slice(id, &mut token).ok() != Some(SHA256_OUTPUT_LEN) {
            return Err(STALE_INSTANCE.into());
        }
        let expected: Token = token[..SHA256_OUTPUT_LEN]
            .try_into()
            .expect("digest length");
        let this = self.clone();
        blocking(move || {
            let mut cache = lock(&this.0.launcher_gate);
            let overrides = this.launcher_overrides()?;
            let (path, metadata) = Catalog::new(&this.0.environment, &overrides)
                .find(&expected, &mut cache)
                .ok_or(STALE_INSTANCE)?;
            let is_example = matches!(&this.0.environment, Environment::Native { example }
                if example.canonicalize().is_ok_and(|root| path.starts_with(root)));
            // The listing already read this instance's launcher files.
            this.select_with(path, is_example, Some(metadata))
        })
        .await
    }

    fn launcher_overrides(&self) -> Result<Overrides, String> {
        let path = self.0.data.join(ROOTS_FILE);
        match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Overrides::new()),
            Err(error) => Err(detail(error)),
            Ok(_) if regular_file(&path)? == path => Ok(read_json(&path)?.unwrap_or_default()),
            Ok(_) => Err("The launcher settings must be in the app data directory.".into()),
        }
    }

    /// `pack` as a launcher here has it installed.
    pub(crate) fn installed(
        &self,
        pack: &InstanceMetadata,
    ) -> Result<Option<(PathBuf, InstanceMetadata)>, String> {
        let mut cache = lock(&self.0.launcher_gate);
        let overrides = self.launcher_overrides()?;
        Ok(Catalog::new(&self.0.environment, &overrides).find_pack(pack, &mut cache))
    }

    /// The launcher whose instance folder holds `game`, that folder, and the
    /// instance's own name in it.
    pub(crate) fn launcher_of(
        &self,
        game: &Path,
    ) -> Result<Option<(LauncherId, PathBuf, OsString)>, String> {
        let overrides = self.launcher_overrides()?;
        let catalog = Catalog::new(&self.0.environment, &overrides);
        Ok(catalog.groups().find_map(|(launcher, roots, custom)| {
            roots.iter().find_map(|root| {
                let root = checked_root(catalog.fixture, launcher, custom, root).ok()?;
                let inside = game.strip_prefix(&root).ok()?;
                let instance = inside.components().next()?.as_os_str().to_owned();
                Some((launcher, root, instance))
            })
        }))
    }

    /// Recognize game roots inside the disposable fixture layout only. This
    /// uses the layout rather than the active override so resetting a launcher
    /// does not revoke already-created QA jobs for an otherwise valid pack.
    pub(crate) fn portable_launcher_instance(&self, path: &Path) -> bool {
        portable_fixture(&self.0.environment).is_some_and(|fixture| is_fixture_game(fixture, path))
    }
}

struct Catalog<'a> {
    fixture: Option<&'a Path>,
    defaults: DefaultRoots,
    overrides: &'a Overrides,
}

impl<'a> Catalog<'a> {
    fn new(environment: &'a Environment, overrides: &'a Overrides) -> Self {
        let fixture = portable_fixture(environment);
        let defaults = match fixture {
            Some(fixture) => LauncherId::ALL.map(|id| vec![fixture_root(fixture, id, false)]),
            None => default_roots(
                std::env::consts::OS,
                std::env::home_dir().as_deref(),
                std::env::var_os(if cfg!(windows) {
                    "APPDATA"
                } else {
                    "XDG_DATA_HOME"
                })
                .as_deref()
                .map(Path::new),
            ),
        };
        Self {
            fixture,
            defaults,
            overrides,
        }
    }

    fn paths(&self, launcher: LauncherId) -> (&[PathBuf], bool) {
        match self.overrides.get(&launcher) {
            Some(path) => (std::slice::from_ref(path), true),
            None => (&self.defaults[launcher as usize], false),
        }
    }

    fn groups(&self) -> impl Iterator<Item = (LauncherId, &[PathBuf], bool)> {
        LauncherId::ALL.into_iter().map(move |launcher| {
            let (paths, custom) = self.paths(launcher);
            (launcher, paths, custom)
        })
    }

    fn list(&self, cache: &mut MetadataCache) -> LauncherList {
        let mut roots = Vec::with_capacity(LauncherId::ALL.len());
        let mut instances = Vec::new();
        let mut seen = HashSet::<Token>::new();
        for (launcher, candidates, custom) in self.groups() {
            let (mut path, mut problem) = (None, None);
            for candidate in candidates {
                let checked = checked_root(self.fixture, launcher, custom, candidate)
                    .and_then(|root| fs::read_dir(&root).map(|_| root).map_err(detail));
                let root = match checked {
                    Ok(root) => root,
                    Err(error) => {
                        if custom || candidate.symlink_metadata().is_ok() {
                            problem = Some(error);
                        }
                        continue;
                    }
                };
                instances.extend(instances_in(&root, launcher).filter_map(|found| {
                    let token = found.game.token();
                    if !seen.insert(token) {
                        return None;
                    }
                    let facts = cache.facts(token, found.home());
                    let played_ms = fs::metadata(found.game.path.join("logs/latest.log"))
                        .and_then(|log| log.modified())
                        .ok()
                        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|at| at.as_millis() as u64);
                    Some(LauncherInstance {
                        id: URL_SAFE_NO_PAD.encode(token),
                        launcher,
                        name: listed_name(facts, found.name)?,
                        path: found.game.path.into_os_string().into_string().ok()?,
                        version: facts.version.clone(),
                        minecraft_version: facts.minecraft_version.clone(),
                        loader: facts.loader.clone(),
                        icon: facts.icon.clone(),
                        played_ms,
                    })
                }));
                if path.is_none() {
                    path = root.into_os_string().into_string().ok();
                }
            }
            if path.is_none() {
                path = candidates
                    .first()
                    .and_then(|path| path_label(path))
                    .map(str::to_owned);
            }
            roots.push(LauncherRoot {
                launcher,
                problem: problem.filter(|_| path.is_none() || custom),
                path,
                custom,
            });
        }
        // Only instances on disk now stay cached.
        cache.0.retain(|token, _| seen.contains(token));
        instances.sort_unstable_by(|left, right| {
            left.launcher
                .cmp(&right.launcher)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.path.cmp(&right.path))
        });
        LauncherList { roots, instances }
    }

    /// Every instance, one in two folders twice.
    fn instances(&self) -> impl Iterator<Item = Found> {
        self.groups()
            .flat_map(move |(launcher, candidates, custom)| {
                let roots = candidates.iter().filter_map(move |candidate| {
                    checked_root(self.fixture, launcher, custom, candidate).ok()
                });
                roots.flat_map(move |root| instances_in(&root, launcher).collect::<Vec<_>>())
            })
    }

    fn find(
        &self,
        expected: &Token,
        cache: &mut MetadataCache,
    ) -> Option<(PathBuf, InstanceMetadata)> {
        let mut instances = self.instances();
        let found = instances.find(|found| found.game.token() == *expected)?;
        Some(found.open(cache))
    }

    /// The instance that is `pack` by what its launcher says of it.
    fn find_pack(
        &self,
        pack: &InstanceMetadata,
        cache: &mut MetadataCache,
    ) -> Option<(PathBuf, InstanceMetadata)> {
        let name = pack.name.as_deref()?.to_lowercase();
        let mut instances = self.instances().map(|found| found.open(cache));
        instances.find(|(_, found)| {
            let same_version = match (&found.version, &pack.version) {
                (Some(found), Some(pack)) => found == pack,
                _ => true,
            };
            let same_name = found.name.as_deref().map(str::to_lowercase);
            same_version && same_name.as_deref() == Some(&name)
        })
    }
}

impl Found {
    fn open(self, cache: &mut MetadataCache) -> (PathBuf, InstanceMetadata) {
        let facts = cache.facts(self.game.token(), self.home());
        let metadata = InstanceMetadata {
            name: listed_name(facts, self.name),
            ..facts.clone()
        };
        (self.game.path, metadata)
    }
}

/// The launcher's own name for the pack, else its folder name; never a path.
fn listed_name(facts: &InstanceMetadata, folder: OsString) -> Option<String> {
    facts
        .name
        .as_deref()
        .filter(|name| !path_like(name))
        .map(str::to_owned)
        .or_else(|| folder.into_string().ok())
}

fn path_like(name: &str) -> bool {
    let bytes = name.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    drive || name.starts_with(['/', '\\']) || name.starts_with("~/") || name.starts_with("~\\")
}

fn joined(base: Option<&Path>, parts: &[&str]) -> Option<PathBuf> {
    let mut path = base?.to_path_buf();
    path.extend(parts);
    Some(path)
}

fn default_roots(os: &str, home: Option<&Path>, data: Option<&Path>) -> DefaultRoots {
    let home = home.filter(|path| path.is_absolute());
    let data = data.filter(|path| path.is_absolute());
    let fallback = match os {
        "windows" if data.is_none() => joined(home, &["AppData", "Roaming"]),
        "linux" if data.is_none() => joined(home, &[".local", "share"]),
        "windows" | "linux" => None,
        "macos" => joined(home, &["Library", "Application Support"]),
        _ => return Default::default(),
    };
    let data = if os == "macos" {
        fallback.as_deref()
    } else {
        data.or(fallback.as_deref())
    };
    let curseforge = if os == "windows" {
        joined(home, &["curseforge", "minecraft", "Instances"])
    } else {
        // CurseForge also offers this standard directory on Linux now.
        joined(home, &["Documents", "curseforge", "minecraft", "Instances"])
    };
    // Modrinth migrated com.modrinth.theseus to ModrinthApp in 0.8.0.
    let modrinth = [
        joined(data, &["ModrinthApp", "profiles"]),
        joined(data, &["com.modrinth.theseus", "profiles"]),
        if os == "linux" {
            joined(
                home,
                &[
                    ".var",
                    "app",
                    "com.modrinth.ModrinthApp",
                    "data",
                    "ModrinthApp",
                    "profiles",
                ],
            )
        } else {
            None
        },
    ];
    let prism = [
        joined(data, &["PrismLauncher", "instances"]),
        match os {
            "windows" => joined(home, &["scoop", "persist", "prismlauncher", "instances"]),
            "linux" => joined(
                home,
                &[
                    ".var",
                    "app",
                    "org.prismlauncher.PrismLauncher",
                    "data",
                    "PrismLauncher",
                    "instances",
                ],
            ),
            _ => None,
        },
    ];
    let multimc = if os == "linux" {
        joined(data, &["multimc", "instances"])
    } else {
        None // Portable builds store instances next to the installation.
    };
    [
        curseforge.into_iter().collect(),
        modrinth.into_iter().flatten().collect(),
        prism.into_iter().flatten().collect(),
        multimc.into_iter().collect(),
    ]
}

fn portable_fixture(environment: &Environment) -> Option<&Path> {
    match environment {
        Environment::Native { .. } => None,
        Environment::Portable { fixture, .. } => Some(fixture),
    }
}

fn fixture_root(fixture: &Path, launcher: LauncherId, custom: bool) -> PathBuf {
    let mut root = fixture.join("launchers");
    if custom {
        root.push("custom");
    }
    root.push(launcher.as_str());
    root
}

fn checked_root(
    fixture: Option<&Path>,
    launcher: LauncherId,
    custom: bool,
    path: &Path,
) -> Result<PathBuf, String> {
    if !path.is_absolute() || path.parent().is_none() || path_label(path).is_none() {
        return Err("Choose an absolute launcher instance directory with a Unicode path.".into());
    }
    // Reject portable shell or persisted paths outside the fixture before any
    // filesystem lookup. The fixture copy itself was canonicalized at startup.
    let expected = fixture.map(|fixture| fixture_root(fixture, launcher, custom));
    if expected.as_deref().is_some_and(|expected| expected != path) {
        return Err("The QA host can only use its configured launcher fixture directory.".into());
    }
    let root = directory(path)?;
    if expected.as_deref().is_some_and(|expected| expected != root) || path_label(&root).is_none() {
        return Err("The launcher root no longer points to a supported directory.".into());
    }
    Ok(root)
}

fn path_label(path: &Path) -> Option<&str> {
    path.to_str()
        .filter(|text| !text.chars().any(char::is_control))
}

fn child_directory(parent: &Path, name: &OsStr) -> Option<(PathBuf, Metadata)> {
    let child = parent.join(name);
    let metadata = child.symlink_metadata().ok()?;
    if !metadata.is_dir() || is_link(&metadata) {
        return None;
    }
    let resolved = child.canonicalize().ok()?;
    let actual_name = resolved.file_name()?;
    // Canonical paths must still be direct children of the checked parent;
    // lower/upper case of a fixed folder name may differ on Windows.
    if resolved.parent() != Some(parent) || !component_matches(actual_name, name) {
        return None;
    }
    Some((resolved, metadata))
}

fn component_matches(actual: &OsStr, expected: &OsStr) -> bool {
    actual == expected || cfg!(windows) && actual.eq_ignore_ascii_case(expected)
}

/// An instance folder as the launcher shows it, and the game directory with
/// `mods` that is either the folder itself or its `.minecraft`.
struct Found {
    name: OsString,
    game: Game,
    nested: bool,
}

impl Found {
    /// Launchers keep their metadata in the instance folder, the parent of a
    /// nested game directory.
    fn home(&self) -> &Path {
        match self.game.path.parent() {
            Some(parent) if self.nested => parent,
            _ => &self.game.path,
        }
    }
}

fn instances_in(root: &Path, launcher: LauncherId) -> impl Iterator<Item = Found> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(move |entry| {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let name = entry.file_name();
            if path_label(Path::new(&name))?.trim().is_empty() {
                return None;
            }
            let (instance, metadata) = child_directory(root, &name)?;
            for subdir in launcher.game_subdirs() {
                if let Some((game, metadata)) = child_directory(&instance, OsStr::new(subdir))
                    && let Some(game) = Game::new(game, &metadata)
                {
                    return Some(Found {
                        name,
                        game,
                        nested: true,
                    });
                }
            }
            Some(Found {
                name,
                game: Game::new(instance, &metadata)?,
                nested: false,
            })
        })
}

fn is_fixture_game(fixture: &Path, path: &Path) -> bool {
    fn check(fixture: &Path, path: &Path) -> Option<()> {
        let mut parts = path.strip_prefix(fixture).ok()?.components();
        if parts.next()?.as_os_str() != "launchers" {
            return None;
        }
        let namespace = parts.next()?.as_os_str();
        let custom = namespace == "custom";
        let key = if custom {
            parts.next()?.as_os_str()
        } else {
            namespace
        };
        let launcher = LauncherId::ALL.into_iter().find(|id| key == id.as_str())?;
        let Component::Normal(name) = parts.next()? else {
            return None;
        };
        if path_label(Path::new(name))?.trim().is_empty() {
            return None;
        }
        let root = checked_root(
            Some(fixture),
            launcher,
            custom,
            &fixture_root(fixture, launcher, custom),
        )
        .ok()?;
        let (mut game, _) = child_directory(&root, name)?;
        match parts.next() {
            Some(Component::Normal(subdir))
                if launcher
                    .game_subdirs()
                    .iter()
                    .any(|part| component_matches(subdir, OsStr::new(part))) =>
            {
                (game, _) = child_directory(&game, subdir)?;
            }
            None => {}
            _ => return None,
        }
        (parts.next().is_none() && game == path).then_some(())?;
        child_directory(&game, OsStr::new("mods"))?;
        Some(())
    }
    check(fixture, path).is_some()
}

struct Game {
    path: PathBuf,
    identity: DirectoryIdentity,
}

impl Game {
    fn new(path: PathBuf, metadata: &Metadata) -> Option<Self> {
        child_directory(&path, OsStr::new("mods"))?;
        let identity = DirectoryIdentity::read(&path, metadata)?;
        Some(Self { path, identity })
    }

    fn token(&self) -> Token {
        let mut hash = Context::new(&SHA256);
        hash.update(&self.identity.volume.to_le_bytes());
        hash.update(&self.identity.file.to_le_bytes());
        hash.update(&self.identity.created.as_secs().to_le_bytes());
        hash.update(&self.identity.created.subsec_nanos().to_le_bytes());
        hash.update(self.path.as_os_str().as_encoded_bytes());
        hash.finish()
            .as_ref()
            .try_into()
            .expect("SHA-256 digest size")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct DirectoryIdentity {
    volume: u64,
    file: u64,
    created: std::time::Duration,
}

impl DirectoryIdentity {
    #[cfg(unix)]
    pub(crate) fn read(_: &Path, metadata: &Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let created = metadata
            .created()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .unwrap_or_default();
        Some(Self {
            volume: metadata.dev(),
            file: metadata.ino(),
            created,
        })
    }

    #[cfg(windows)]
    pub(crate) fn read(path: &Path, _: &Metadata) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

        let dir = fs::OpenOptions::new()
            .access_mode(0)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        // Neither for a junction or a link; a map can be a zip.
        let kind = dir.metadata().ok()?;
        if !kind.is_dir() && !kind.is_file() {
            return None;
        }
        let info = winapi_util::file::information(dir).ok()?;
        Some(Self {
            volume: info.volume_serial_number(),
            file: info.file_index(),
            // This value is a count of 100 ns intervals; use it as an identity
            // component, not a wall-clock timestamp.
            created: std::time::Duration::from_nanos(info.creation_time().unwrap_or(0)),
        })
    }
}

#[cfg(test)]
mod tests;
