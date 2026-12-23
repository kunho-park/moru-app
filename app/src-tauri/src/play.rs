//! Playing the pack a translation went into. Prism Launcher and MultiMC
//! start an instance by the name of its folder; the others only open.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::launchers::LauncherId;
use crate::{Environment, Workbench, blocking, detail};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Play {
    /// The launcher starts this very pack.
    Start,
    /// It only opens.
    Open,
}

struct Launcher {
    program: PathBuf,
    args: Vec<OsString>,
}

impl Workbench {
    /// What the launcher of a job's pack can do; `None` when it is not found.
    pub async fn play_options(&self, id: String) -> Result<Option<Play>, String> {
        let this = self.clone();
        blocking(move || Ok(this.player(&id)?.map(|(play, _)| play))).await
    }

    /// Start the pack of a job in its launcher, or open the launcher.
    pub async fn play(&self, id: String) -> Result<(), String> {
        let this = self.clone();
        blocking(move || {
            let (_, launcher) = this
                .player(&id)?
                .ok_or("launcher-missing: The pack's launcher was not found.")?;
            let mut child = Command::new(&launcher.program)
                .args(&launcher.args)
                // An app image's own libraries are not the launcher's.
                .env_remove("LD_LIBRARY_PATH")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(detail)?;
            std::thread::spawn(move || child.wait());
            Ok(())
        })
        .await
    }

    fn player(&self, id: &str) -> Result<Option<(Play, Launcher)>, String> {
        let job = self.open_job(id)?;
        let Some((launcher, root, instance)) = self.launcher_of(Path::new(&job.record.modpack))?
        else {
            return Ok(None);
        };
        let starts = matches!(launcher, LauncherId::Prism | LauncherId::Multimc);
        let mut args: Vec<OsString> = Vec::new();
        if starts {
            args.extend(["--launch".into(), instance]);
        }
        let play = if starts { Play::Start } else { Play::Open };
        if let Environment::Portable { fixture, .. } = &self.0.environment {
            let program = fixture.join("launchers/bin").join(launcher.as_str());
            return Ok(program
                .is_file()
                .then_some((play, Launcher { program, args })));
        }
        Ok(installed(launcher, &root, args).map(|launcher| (play, launcher)))
    }
}

fn first_file(candidates: impl IntoIterator<Item = Option<PathBuf>>) -> Option<PathBuf> {
    candidates.into_iter().flatten().find(|path| path.is_file())
}

#[cfg(windows)]
fn installed(launcher: LauncherId, root: &Path, args: Vec<OsString>) -> Option<Launcher> {
    let beside = |name: &str| Some(root.parent()?.join(name));
    let local = |name: &str| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(name));
    let home = |name: &str| Some(std::env::home_dir()?.join(name));
    let program = match launcher {
        LauncherId::Prism => first_file([
            beside("prismlauncher.exe"),
            local(r"Programs\PrismLauncher\prismlauncher.exe"),
            home(r"scoop\apps\prismlauncher\current\prismlauncher.exe"),
        ]),
        LauncherId::Multimc => first_file([beside("MultiMC.exe")]),
        LauncherId::Modrinth => first_file([
            local(r"Modrinth App\Modrinth App.exe"),
            registered("modrinth", "modrinth"),
        ]),
        LauncherId::Curseforge => first_file([registered("curseforge", "curseforge")]),
    }?;
    Some(Launcher { program, args })
}

/// The program that opens `scheme:` links, when it is `maker`'s own: another
/// launcher may have taken the links over.
#[cfg(windows)]
fn registered(scheme: &str, maker: &str) -> Option<PathBuf> {
    let key = format!(r"Software\Classes\{scheme}\shell\open\command");
    let command = windows_registry::CURRENT_USER
        .open(&key)
        .or_else(|_| windows_registry::LOCAL_MACHINE.open(&key))
        .and_then(|key| key.get_string(""))
        .ok()?;
    let program = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split(" \"%1").next()?,
    };
    let program = PathBuf::from(program);
    let name = program.file_stem()?.to_str()?.to_ascii_lowercase();
    (program.is_absolute() && name.contains(maker)).then_some(program)
}

#[cfg(target_os = "macos")]
fn installed(launcher: LauncherId, root: &Path, args: Vec<OsString>) -> Option<Launcher> {
    let app = |name: &str| {
        [
            Some(PathBuf::from("/Applications")),
            std::env::home_dir().map(|home| home.join("Applications")),
        ]
        .into_iter()
        .flatten()
        .map(|folder| folder.join(name))
        .find(|app| app.is_dir())
    };
    let inside = |app: Option<PathBuf>, name: &str| Some(app?.join("Contents/MacOS").join(name));
    let open = |app: Option<PathBuf>| {
        Some(Launcher {
            program: "/usr/bin/open".into(),
            args: vec!["-a".into(), app?.into()],
        })
    };
    let program = match launcher {
        LauncherId::Prism => first_file([inside(app("Prism Launcher.app"), "prismlauncher")]),
        // It keeps its instances inside the app.
        LauncherId::Multimc => first_file([
            root.ancestors().nth(2).map(|app| app.join("MacOS/MultiMC")),
            inside(app("MultiMC.app"), "MultiMC"),
        ]),
        LauncherId::Modrinth => return open(app("Modrinth App.app")),
        LauncherId::Curseforge => return open(app("CurseForge.app")),
    }?;
    Some(Launcher { program, args })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn installed(launcher: LauncherId, root: &Path, args: Vec<OsString>) -> Option<Launcher> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let on_path = |names: &[&str]| {
        std::env::split_paths(&path)
            .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
            .find(|program| program.is_file())
    };
    let (flatpak, names): (_, &[&str]) = match launcher {
        LauncherId::Prism => (Some("org.prismlauncher.PrismLauncher"), &["prismlauncher"]),
        LauncherId::Modrinth => (
            Some("com.modrinth.ModrinthApp"),
            &["ModrinthApp", "modrinth-app"],
        ),
        LauncherId::Multimc => (None, &["multimc"]),
        LauncherId::Curseforge => (None, &["curseforge"]),
    };
    if let Some(app) = flatpak
        && root.components().any(|part| part.as_os_str() == app)
    {
        let mut run: Vec<OsString> = vec!["run".into(), app.into()];
        run.extend(args);
        return Some(Launcher {
            program: on_path(&["flatpak"])?,
            args: run,
        });
    }
    let program = on_path(names).or_else(|| {
        let beside = root.parent().map(|folder| folder.join("MultiMC"));
        (launcher == LauncherId::Multimc)
            .then(|| first_file([beside, Some("/opt/multimc/run.sh".into())]))?
    })?;
    Some(Launcher { program, args })
}
