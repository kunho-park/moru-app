use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use url::Url;

use super::*;
use crate::{Shell, ToolPickKind};

#[derive(Default)]
struct FixtureShell(Mutex<Option<PathBuf>>);

impl Shell for FixtureShell {
    fn pick_folder(&self, purpose: FolderPurpose, _: &str) -> Result<Option<PathBuf>, String> {
        assert!(matches!(purpose, FolderPurpose::LauncherRoot(_)));
        Ok(lock(&self.0).take())
    }

    fn pick_tool_path(&self, _: ToolPickKind, _: &str) -> Result<Option<PathBuf>, String> {
        Err("Unexpected tool picker.".into())
    }

    fn confirm(&self, _: &str, _: &str) -> Result<bool, String> {
        Err("Unexpected confirmation.".into())
    }

    fn open_browser(&self, _: &Url) -> Result<(), String> {
        Err("Unexpected browser invocation.".into())
    }
}

fn fixture_workbench(base: &Path, fixture: &Path, shell: Arc<FixtureShell>) -> Workbench {
    Workbench::new(
        base.join("app-data"),
        Environment::Portable {
            fixture: fixture.to_path_buf(),
            model_origin: None,
            web_origin: None,
        },
        shell,
    )
    .unwrap()
}

fn fixture() -> (TempDir, PathBuf, Arc<FixtureShell>, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().canonicalize().unwrap().join("fixture");
    fs::create_dir(&fixture).unwrap();
    let shell = Arc::new(FixtureShell::default());
    let workbench = fixture_workbench(fixture.parent().unwrap(), &fixture, shell.clone());
    (temp, fixture, shell, workbench)
}

fn game(root: &Path, name: &str, subdir: Option<&str>) -> PathBuf {
    let mut path = root.join(name);
    path.extend(subdir);
    fs::create_dir_all(path.join("mods")).unwrap();
    path
}

#[test]
fn native_roots_match_platform_data_directories() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let data = temp.path().join("data");
    let at = |base: &Path, parts: &[&str]| joined(Some(base), parts).unwrap();
    let [curse, modrinth, prism, multimc] = default_roots("windows", Some(&home), Some(&data));
    assert_eq!(
        curse,
        [at(&home, &["curseforge", "minecraft", "Instances"])]
    );
    assert_eq!(modrinth[0], at(&data, &["ModrinthApp", "profiles"]));
    assert_eq!(
        modrinth[1],
        at(&data, &["com.modrinth.theseus", "profiles"])
    );
    assert_eq!(prism[0], at(&data, &["PrismLauncher", "instances"]));
    assert_eq!(
        prism[1],
        at(&home, &["scoop", "persist", "prismlauncher", "instances"])
    );
    assert!(multimc.is_empty());

    let [curse, modrinth, prism, multimc] = default_roots("macos", Some(&home), Some(&data));
    let support = at(&home, &["Library", "Application Support"]);
    let documents = at(
        &home,
        &["Documents", "curseforge", "minecraft", "Instances"],
    );
    assert_eq!(curse.as_slice(), std::slice::from_ref(&documents));
    assert_eq!(modrinth[0], at(&support, &["ModrinthApp", "profiles"]));
    assert_eq!(prism, [at(&support, &["PrismLauncher", "instances"])]);
    assert!(multimc.is_empty());

    let [curse, modrinth, prism, multimc] = default_roots("linux", Some(&home), Some(&data));
    assert_eq!(curse, [documents]);
    let flatpak = at(&home, &[".var", "app"]);
    assert_eq!(modrinth[0], at(&data, &["ModrinthApp", "profiles"]));
    assert_eq!(
        modrinth[2],
        at(
            &flatpak,
            &[
                "com.modrinth.ModrinthApp",
                "data",
                "ModrinthApp",
                "profiles",
            ]
        )
    );
    assert_eq!(
        prism[1],
        at(
            &flatpak,
            &[
                "org.prismlauncher.PrismLauncher",
                "data",
                "PrismLauncher",
                "instances",
            ]
        )
    );
    assert_eq!(multimc, [at(&data, &["multimc", "instances"])]);

    let relative = Some(Path::new("relative"));
    let [_, _, prism, _] = default_roots("linux", Some(&home), relative);
    assert_eq!(
        prism[0],
        at(&home, &[".local", "share", "PrismLauncher", "instances"])
    );
}

#[tokio::test]
async fn lists_only_direct_instances_with_real_mod_directories() {
    let (_temp, fixture, _shell, workbench) = fixture();
    let cf = fixture_root(&fixture, LauncherId::Curseforge, false);
    let prism = fixture_root(&fixture, LauncherId::Prism, false);
    let mmc = fixture_root(&fixture, LauncherId::Multimc, false);
    let alpha = game(&cf, "Alpha", None);
    let zeta = game(&cf, "제타", None);
    let nested = game(&cf.join("Wrapper"), "Nested", None);
    fs::create_dir_all(cf.join("Not a pack")).unwrap();
    fs::write(cf.join("Not a pack").join("mods"), b"").unwrap();
    // An existing but non-game .minecraft must not hide a valid minecraft.
    fs::create_dir_all(prism.join("Prism Pack").join(".minecraft")).unwrap();
    let prism_game = game(&prism, "Prism Pack", Some("minecraft"));
    let mmc_game = game(&mmc, "MultiMC Pack", Some(".minecraft"));
    game(&mmc, "MultiMC Pack", Some("minecraft"));

    let list = workbench.list_launchers().await.unwrap();
    assert_eq!(list.roots.len(), 4);
    assert!(list.roots.iter().all(|root| !root.custom));
    let actual: Vec<_> = list
        .instances
        .iter()
        .map(|instance| {
            (
                instance.launcher,
                instance.name.as_str(),
                Path::new(&instance.path),
            )
        })
        .collect();
    assert_eq!(
        actual,
        [
            (LauncherId::Curseforge, "Alpha", alpha.as_path()),
            (LauncherId::Curseforge, "제타", zeta.as_path()),
            (LauncherId::Prism, "Prism Pack", prism_game.as_path()),
            (LauncherId::Multimc, "MultiMC Pack", mmc_game.as_path()),
        ]
    );
    assert!(!workbench.portable_launcher_instance(&nested));
    assert!(workbench.selection().is_err());
    assert_eq!(
        serde_json::to_value(&list).unwrap()["instances"][0]["launcher"],
        "curseforge"
    );
}

#[tokio::test]
async fn native_selection_revalidates_replaced_directory_and_updates_shared_selection() {
    let (_temp, fixture, _shell, workbench) = fixture();
    let root = fixture_root(&fixture, LauncherId::Modrinth, false);
    let path = game(&root, "Modpack", None);
    let previous = workbench
        .list_launchers()
        .await
        .unwrap()
        .instances
        .remove(0);
    fs::rename(&path, fixture.join("original")).unwrap();
    assert_eq!(game(&root, "Modpack", None), path);

    assert!(
        workbench
            .select_launcher_instance(previous.id)
            .await
            .is_err()
    );
    assert!(workbench.selection().is_err());
    let current = workbench
        .list_launchers()
        .await
        .unwrap()
        .instances
        .remove(0);
    assert_eq!(
        workbench
            .select_launcher_instance(current.id)
            .await
            .unwrap(),
        current.path
    );
    assert_eq!(workbench.selection().unwrap().path, path);
    assert!(workbench.portable_launcher_instance(&path));
    assert!(
        workbench
            .select_launcher_instance(current.path)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn custom_root_replaces_default_persists_on_restart_and_reset_restores_default() {
    let (_temp, fixture, shell, workbench) = fixture();
    let launcher = LauncherId::Curseforge;
    game(&fixture_root(&fixture, launcher, false), "Default", None);
    let custom = fixture_root(&fixture, launcher, true);
    let relocated = game(&custom, "Relocated", None);
    let original_id = workbench
        .list_launchers()
        .await
        .unwrap()
        .instances
        .remove(0)
        .id;
    *lock(&shell.0) = Some(custom.clone());

    let configured = workbench
        .choose_launcher_root(launcher, false)
        .await
        .unwrap();
    assert!(configured.roots[0].custom);
    assert_eq!(
        configured.roots[0].path.as_deref().map(Path::new),
        Some(custom.as_path())
    );
    assert_eq!(configured.instances.len(), 1);
    assert_eq!(configured.instances[0].name, "Relocated");
    assert!(
        workbench
            .select_launcher_instance(original_id)
            .await
            .is_err()
    );

    let restarted = fixture_workbench(fixture.parent().unwrap(), &fixture, shell);
    // No queued path simulates cancel; the prior persisted override survives.
    let cancelled = restarted
        .choose_launcher_root(launcher, false)
        .await
        .unwrap();
    assert!(cancelled.roots[0].custom);
    assert_eq!(cancelled.instances[0].id, configured.instances[0].id);
    let reset = restarted
        .choose_launcher_root(launcher, true)
        .await
        .unwrap();
    assert!(!reset.roots[0].custom);
    assert_eq!(reset.instances.len(), 1);
    assert_eq!(reset.instances[0].name, "Default");
    assert!(restarted.portable_launcher_instance(&relocated));
}

#[tokio::test]
async fn portable_roots_cannot_use_an_outside_pick_or_persisted_override() {
    let (_temp, fixture, shell, workbench) = fixture();
    let launcher = LauncherId::Modrinth;
    let foreign = fixture.parent().unwrap().join("untrusted-host-root");
    let outside_game = game(&foreign, "Outside", None);
    *lock(&shell.0) = Some(foreign.clone());
    assert!(
        workbench
            .choose_launcher_root(launcher, false)
            .await
            .is_err()
    );
    assert!(
        workbench
            .list_launchers()
            .await
            .unwrap()
            .instances
            .is_empty()
    );
    assert!(!workbench.portable_launcher_instance(&outside_game));

    write_json(
        &workbench.0.data.join(ROOTS_FILE),
        &Overrides::from([(launcher, foreign)]),
    )
    .unwrap();
    assert!(
        workbench
            .list_launchers()
            .await
            .unwrap()
            .instances
            .is_empty()
    );
}

#[test]
fn shared_roots_keep_one_pack_in_launcher_order() {
    let temp = tempfile::tempdir().unwrap();
    let shared = temp.path().canonicalize().unwrap().join("instances");
    game(&shared, "Zulu", None);
    game(&shared, "Alpha", None);
    let overrides = Overrides::from([
        (LauncherId::Prism, shared.clone()),
        (LauncherId::Curseforge, shared),
    ]);
    let catalog = Catalog {
        fixture: None,
        defaults: Default::default(),
        overrides: &overrides,
    };
    let list = catalog.list(&mut MetadataCache::default());
    let found: Vec<_> = list
        .instances
        .iter()
        .map(|entry| (entry.launcher, entry.name.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (LauncherId::Curseforge, "Alpha"),
            (LauncherId::Curseforge, "Zulu")
        ]
    );
}

fn icon(path: &Path) {
    let mut bytes = Vec::new();
    let mut png = png::Encoder::new(&mut bytes, 2, 2);
    png.set_color(png::ColorType::Rgba);
    png.write_header()
        .unwrap()
        .write_image_data(&[200; 16])
        .unwrap();
    fs::write(path, bytes).unwrap();
}

async fn only(workbench: &Workbench) -> LauncherInstance {
    let mut list = workbench.list_launchers().await.unwrap().instances;
    assert_eq!(list.len(), 1);
    list.remove(0)
}

#[tokio::test]
async fn listed_instances_carry_launcher_metadata_and_never_a_path_as_name() {
    let (_temp, fixture, _shell, workbench) = fixture();
    let cf = fixture_root(&fixture, LauncherId::Curseforge, false);
    let prism = fixture_root(&fixture, LauncherId::Prism, false);
    let curse = game(&cf, "FTB Evolution Lite", None);
    fs::write(
        curse.join("minecraftinstance.json"),
        r#"{"name":"FTB Evolution","gameVersion":"1.21.1","installPath":"/home/someone/Instances",
            "baseModLoader":{"name":"neoforge-21.1.172","minecraftVersion":"1.21.1"},
            "manifest":{"version":"1.4.0"}}"#,
    )
    .unwrap();
    icon(&curse.join("icon.png"));
    // Prism keeps its metadata beside the game directory, not in it.
    let nested = game(&prism, "Prism Folder", Some(".minecraft"));
    let home = nested.parent().unwrap();
    fs::write(
        home.join("instance.cfg"),
        "InstanceType=OneSix\nname=Prism Evolution\n",
    )
    .unwrap();
    fs::write(
        home.join("mmc-pack.json"),
        r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},
            {"uid":"net.minecraftforge","version":"47.2.0"}]}"#,
    )
    .unwrap();
    let bare = game(
        &fixture_root(&fixture, LauncherId::Modrinth, false),
        "Bare",
        None,
    );
    let unix = game(&cf, "Unix", None);
    let manifest = serde_json::json!({
        "manifestType": "minecraftModpack",
        "name": unix.to_str().unwrap(),
    });
    fs::write(unix.join("manifest.json"), manifest.to_string()).unwrap();
    let drive = game(&cf, "Drive", None);
    fs::write(
        drive.join("manifest.json"),
        r#"{"manifestType":"minecraftModpack","name":"C:\\Users\\someone\\Pack"}"#,
    )
    .unwrap();
    let spoofed = game(&cf, "Spoofed", None);
    fs::write(
        spoofed.join("manifest.json"),
        "{\"manifestType\":\"minecraftModpack\",\"name\":\"\u{202e}kcap\"}",
    )
    .unwrap();

    let list = workbench.list_launchers().await.unwrap();
    let row = |path: &Path| {
        list.instances
            .iter()
            .find(|row| Path::new(&row.path) == path)
            .unwrap()
    };
    let curse = row(&curse);
    assert_eq!(
        (
            curse.name.as_str(),
            curse.version.as_deref(),
            curse.minecraft_version.as_deref(),
            curse.loader.as_deref()
        ),
        (
            "FTB Evolution",
            Some("1.4.0"),
            Some("1.21.1"),
            Some("neoforge-21.1.172")
        )
    );
    assert!(
        curse
            .icon
            .as_deref()
            .is_some_and(|icon| icon.starts_with("data:image/png;base64,"))
    );
    let prism = row(&nested);
    assert_eq!(
        (
            prism.name.as_str(),
            prism.minecraft_version.as_deref(),
            prism.loader.as_deref()
        ),
        ("Prism Evolution", Some("1.20.1"), Some("Forge 47.2.0"))
    );
    let bare = row(&bare);
    assert_eq!(bare.name, "Bare");
    assert!(bare.version.is_none() && bare.loader.is_none() && bare.icon.is_none());
    assert_eq!(row(&unix).name, "Unix");
    assert_eq!(row(&drive).name, "Drive");
    // Without the mark that turns it around, the name reads as it is written.
    assert_eq!(row(&spoofed).name, "kcap");
    assert!(
        list.instances
            .iter()
            .all(|row| !row.name.contains(['/', '\\']) && row.name != ".minecraft")
    );

    // Picking the nested game keeps the listed facts, not a `.minecraft` name.
    workbench
        .select_launcher_instance(prism.id.clone())
        .await
        .unwrap();
    assert_eq!(workbench.selection().unwrap().path, nested);
    let selected = workbench.selected_instance().await.unwrap().unwrap();
    assert_eq!(selected.name.as_deref(), Some("Prism Evolution"));
    assert_eq!(selected.loader.as_deref(), Some("Forge 47.2.0"));
}

#[tokio::test]
async fn listed_metadata_is_bounded_read_once_and_dropped_with_its_instance() {
    use std::io::Write;

    let (_temp, fixture, _shell, workbench) = fixture();
    let pack = game(
        &fixture_root(&fixture, LauncherId::Modrinth, false),
        "Pack",
        None,
    );
    let manifest = pack.join("manifest.json");
    let manifest_with = |name: &str, version: &str| {
        format!(r#"{{"manifestType":"minecraftModpack","name":"{name}","version":"{version}"}}"#)
    };
    fs::write(&manifest, manifest_with("First", "1.0")).unwrap();
    assert_eq!(only(&workbench).await.name, "First");

    // Same size and time: the next listing reuses what it read.
    let modified = fs::metadata(&manifest).unwrap().modified().unwrap();
    fs::write(&manifest, manifest_with("Other", "1.0")).unwrap();
    fs::File::options()
        .write(true)
        .open(&manifest)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(only(&workbench).await.name, "First");

    fs::write(&manifest, manifest_with("Second", "2.0")).unwrap();
    let changed = only(&workbench).await;
    assert_eq!(
        (changed.name.as_str(), changed.version.as_deref()),
        ("Second", Some("2.0"))
    );

    // A file over the limit is skipped, as for a picked folder.
    let mut huge = fs::File::create(pack.join("minecraftinstance.json")).unwrap();
    let limit = moru_core::scanner::minecraft_version::LAUNCHER_FILE_LIMIT;
    let pad = "x".repeat(usize::try_from(limit).unwrap());
    write!(huge, r#"{{"name":"Huge","pad":"{pad}"}}"#).unwrap();
    drop(huge);
    assert_eq!(only(&workbench).await.name, "Second");

    fs::remove_dir_all(&pack).unwrap();
    assert!(
        workbench
            .list_launchers()
            .await
            .unwrap()
            .instances
            .is_empty()
    );
    assert!(lock(&workbench.0.launcher_gate).0.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn links_at_the_root_wrapper_game_or_mods_boundary_never_authorize_a_pack() {
    use std::os::unix::fs::symlink;

    let (_temp, fixture, _shell, workbench) = fixture();
    let cf = fixture_root(&fixture, LauncherId::Curseforge, false);
    let prism = fixture_root(&fixture, LauncherId::Prism, false);
    let foreign = fixture.parent().unwrap().join("untrusted-host-root");
    let foreign_game = game(&foreign, "Outside", None);
    let normal = game(&cf, "Normal", None);
    let first = workbench
        .list_launchers()
        .await
        .unwrap()
        .instances
        .remove(0);

    fs::create_dir_all(cf.join("Mods link")).unwrap();
    symlink(foreign_game.join("mods"), cf.join("Mods link").join("mods")).unwrap();
    symlink(&foreign_game, cf.join("Pack link")).unwrap();
    fs::create_dir_all(prism.join("Game link")).unwrap();
    symlink(&foreign_game, prism.join("Game link").join(".minecraft")).unwrap();
    symlink(
        &foreign,
        fixture_root(&fixture, LauncherId::Modrinth, false),
    )
    .unwrap();
    fs::rename(&normal, fixture.join("moved")).unwrap();
    symlink(fixture.join("moved"), &normal).unwrap();

    assert!(
        workbench
            .list_launchers()
            .await
            .unwrap()
            .instances
            .is_empty()
    );
    assert!(workbench.select_launcher_instance(first.id).await.is_err());
    assert!(!workbench.portable_launcher_instance(&normal));
}
