//! Finding Claude Code, and starting it so that only the account the person
//! signed in with can pay.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

use tokio::process::Command;

use super::process;

/// The oldest version moru runs. Before it, asking who is signed in could
/// sign the person out, or leave a lock that held up the next run.
pub const MINIMUM: Version = Version(2, 1, 325);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl Version {
    /// What `claude --version` prints: `2.1.353 (Claude Code)`. Another
    /// program of the same name prints something else.
    pub(super) fn parse(printed: &str) -> Option<Version> {
        let (number, name) = printed.trim().split_once(' ')?;
        if name.trim() != "(Claude Code)" {
            return None;
        }
        let mut parts = number.split(['.', '-', '+']).map(str::parse);
        let mut next = || parts.next()?.ok();
        Some(Version(next()?, next()?, next()?))
    }
}

/// Where programs are looked for, and the environment they are given.
#[derive(Clone)]
pub(super) struct Computer {
    pub(super) vars: Vec<(OsString, OsString)>,
    pub(super) home: Option<PathBuf>,
}

/// Variables whose names start like Claude Code's own but only say where its
/// files are or how it reaches the network.
const KEPT: [&str; 8] = [
    "ANTHROPIC_CONFIG_DIR",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_CERT_STORE",
    "CLAUDE_CODE_CLIENT_CERT",
    "CLAUDE_CODE_CLIENT_KEY",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
    "CLAUDE_CODE_GIT_BASH_PATH",
    "CLAUDE_CODE_PROXY_RESOLVES_HOSTS",
];

/// The ones of the rest that would have picked another account, or somebody
/// else to pay. The person is told they do not count here.
fn picks_account(name: &str) -> bool {
    matches!(
        name,
        "ANTHROPIC_API_KEY"
            | "ANTHROPIC_AUTH_TOKEN"
            | "ANTHROPIC_BASE_URL"
            | "ANTHROPIC_CUSTOM_HEADERS"
            | "ANTHROPIC_PROFILE"
            | "ANTHROPIC_UNIX_SOCKET"
            | "CLAUDE_CODE_OAUTH_TOKEN"
            | "CLAUDE_CODE_OAUTH_REFRESH_TOKEN"
    ) || name.starts_with("CLAUDE_CODE_USE_")
}

/// Whether a run must not see `name`: it switches the account, the model or
/// how much the model thinks behind moru's back.
fn withheld(name: &str) -> bool {
    let own = name.starts_with("ANTHROPIC_") || name.starts_with("CLAUDE");
    (own && !KEPT.contains(&name))
        || name.starts_with("DISABLE_PROMPT_CACHING")
        || matches!(
            name,
            "MAX_THINKING_TOKENS" | "DISABLE_INTERLEAVED_THINKING" | "API_TIMEOUT_MS"
        )
}

/// Windows does not tell the letter case of a name apart.
fn canonical(name: &OsStr) -> String {
    let name = name.to_string_lossy();
    if cfg!(windows) {
        name.to_uppercase()
    } else {
        name.into_owned()
    }
}

impl Computer {
    pub(super) fn this() -> Computer {
        Computer {
            vars: std::env::vars_os().collect(),
            home: std::env::home_dir(),
        }
    }

    fn var(&self, name: &str) -> Option<&OsStr> {
        self.vars
            .iter()
            .find(|(known, value)| canonical(known) == name && !value.is_empty())
            .map(|(_, value)| value.as_os_str())
    }

    /// Names of the variables a run is not given although they are set, where
    /// they would have changed who pays.
    pub(super) fn ignored(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .vars
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, _)| canonical(name))
            .filter(|name| picks_account(name))
            .collect();
        names.sort();
        names
    }

    /// Every copy of Claude Code worth a look, the terminal's own first.
    pub(super) fn copies(&self) -> Vec<PathBuf> {
        let names: &[&str] = if cfg!(windows) {
            &["claude.exe", "claude.cmd"]
        } else {
            &["claude"]
        };
        let path = self.var("PATH").unwrap_or_default();
        let mut found: Vec<PathBuf> = Vec::new();
        let on_path = std::env::split_paths(path)
            .filter(|dir| dir.is_absolute() && !opens_the_desktop_app(dir))
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)));
        for file in on_path.chain(self.usual_places()) {
            if let Some(file) = runnable(&file)
                && !found.contains(&file)
            {
                found.push(file);
            }
        }
        found
    }

    /// Where Anthropic's installers and the package managers they name put
    /// it. An app opened from the desktop does not have them on its PATH.
    fn usual_places(&self) -> Vec<PathBuf> {
        let mut places = Vec::new();
        if cfg!(windows) {
            let mut under = |root: Option<&Path>, files: &[&str]| {
                places.extend(
                    root.iter()
                        .flat_map(|root| files.iter().map(|f| root.join(f))),
                );
            };
            let folder = |name: &str| self.var(name).map(Path::new);
            under(
                self.home.as_deref(),
                &[
                    r".local\bin\claude.exe",
                    r".bun\bin\claude.exe",
                    r".volta\bin\claude.exe",
                    r"scoop\shims\claude.exe",
                ],
            );
            under(
                folder("LOCALAPPDATA"),
                &[
                    r"Microsoft\WinGet\Links\claude.exe",
                    r"pnpm\claude.cmd",
                    r"pnpm\bin\claude.cmd",
                ],
            );
            under(folder("APPDATA"), &[r"npm\claude.cmd"]);
            under(folder("PROGRAMFILES"), &[r"nodejs\claude.cmd"]);
            return places;
        }
        if let Some(home) = &self.home {
            for file in [
                ".local/bin/claude",
                ".claude/local/claude",
                ".npm-global/bin/claude",
                ".bun/bin/claude",
                ".volta/bin/claude",
                "Library/pnpm/claude",
                ".local/share/pnpm/claude",
                ".local/share/mise/shims/claude",
                ".asdf/shims/claude",
            ] {
                places.push(home.join(file));
            }
            // nvm keeps one per Node version, and links none of them.
            let mut nodes: Vec<PathBuf> = std::fs::read_dir(home.join(".nvm/versions/node"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path().join("bin/claude"))
                .collect();
            nodes.sort_by_key(|file| std::cmp::Reverse(modified(file)));
            places.extend(nodes);
        }
        for dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/home/linuxbrew/.linuxbrew/bin",
            "/usr/bin",
        ] {
            places.push(Path::new(dir).join("claude"));
        }
        places
    }
}

fn modified(file: &Path) -> Option<std::time::SystemTime> {
    file.metadata().and_then(|meta| meta.modified()).ok()
}

/// The folders where Windows keeps a `claude.exe` that opens the chat app.
fn opens_the_desktop_app(dir: &Path) -> bool {
    cfg!(windows)
        && dir.components().any(|part| {
            let part = part.as_os_str();
            part.eq_ignore_ascii_case("WindowsApps") || part.eq_ignore_ascii_case("AnthropicClaude")
        })
}

/// `file` as it is best started, if it is a program at all.
pub(super) fn runnable(file: &Path) -> Option<PathBuf> {
    let meta = file.metadata().ok()?;
    (meta.is_file() && executable(&meta))
        .then(|| behind_npm(file).unwrap_or_else(|| file.to_owned()))
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    true
}

/// npm's `claude.cmd` only starts the program it installed next to it. Going
/// straight there leaves cmd.exe, and its rules for quoting, out of it.
fn behind_npm(file: &Path) -> Option<PathBuf> {
    if !file.extension()?.eq_ignore_ascii_case("cmd") {
        return None;
    }
    let mut program = file.parent()?.join("node_modules");
    program.extend(["@anthropic-ai", "claude-code", "bin", "claude.exe"]);
    program.is_file().then_some(program)
}

/// One installed Claude Code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Program {
    Here(PathBuf),
    /// In the default Linux distribution of a Windows computer, at its path
    /// there.
    Wsl {
        wsl: PathBuf,
        program: String,
    },
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Program::Here(path) => write!(f, "{}", path.display()),
            Program::Wsl { program, .. } => write!(f, "WSL: {program}"),
        }
    }
}

/// The line a run inside WSL starts its error output with: its process id
/// there, since ending `wsl.exe` does not end what it started.
pub(super) const WSL_PID: &str = "moru-pid ";

impl Program {
    /// A run with `args` and with `set` in its environment, where nothing the
    /// person's environment says picks another account.
    pub(super) fn command<'a>(
        &self,
        computer: &Computer,
        set: impl IntoIterator<Item = (&'a str, OsString)>,
        args: impl IntoIterator<Item = OsString>,
    ) -> Command {
        match self {
            Program::Here(path) => {
                let mut command = Command::new(path);
                command.env_clear();
                command.envs(
                    computer
                        .vars
                        .iter()
                        .filter(|(name, _)| !withheld(&canonical(name)))
                        .map(|(name, value)| (name, value)),
                );
                // What an npm install starts with lives next to it.
                let own = path.parent().map(Path::to_owned);
                let known = computer.var("PATH").unwrap_or_default();
                if let Ok(path) =
                    std::env::join_paths(own.into_iter().chain(std::env::split_paths(known)))
                {
                    command.env("PATH", path);
                }
                command.envs(set).args(args);
                command
            }
            Program::Wsl { wsl, program } => {
                let mut command = Command::new(wsl);
                // Windows variables cross only by this list.
                command.env_remove("WSLENV");
                command.args(["--exec", "/bin/sh", "-c"]);
                command.arg(format!(
                    "echo \"{WSL_PID}$$\" >&2; exec /usr/bin/env \"$@\""
                ));
                command.arg("sh");
                command.args(set.into_iter().map(|(name, value)| {
                    let mut pair = OsString::from(name);
                    pair.push("=");
                    pair.push(value);
                    pair
                }));
                command.arg(program).args(args);
                command
            }
        }
    }
}

impl Program {
    /// `file`, a path on this computer, as the program has to be told it.
    pub(super) async fn sees(&self, file: &Path) -> std::io::Result<OsString> {
        let Program::Wsl { wsl, .. } = self else {
            return Ok(file.into());
        };
        let mut ask = Command::new(wsl);
        ask.args(["--exec", "wslpath", "-a", "-u"]).arg(file);
        let printed = process::run(ask, std::time::Duration::from_secs(30)).await?;
        let path = printed.out.trim();
        if path.starts_with('/') {
            Ok(path.into())
        } else {
            Err(std::io::Error::other(format!(
                "Linux does not see {}",
                file.display()
            )))
        }
    }
}

/// `wsl.exe`, on a Windows computer with a Linux distribution.
pub(super) fn wsl_of(computer: &Computer) -> Option<PathBuf> {
    if !cfg!(windows) || !wsl_registered() {
        return None;
    }
    let wsl = Path::new(computer.var("SYSTEMROOT")?).join(r"System32\wsl.exe");
    wsl.is_file().then_some(wsl)
}

/// Asked of the registry: on a computer without a distribution `wsl.exe`
/// itself offers to install one.
#[cfg(windows)]
fn wsl_registered() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Lxss")
        .and_then(|key| key.get_string("DefaultDistribution"))
        .is_ok_and(|distribution| !distribution.is_empty())
}

#[cfg(not(windows))]
fn wsl_registered() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer(vars: &[(&str, &str)], home: Option<&Path>) -> Computer {
        Computer {
            vars: vars
                .iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
            home: home.map(Path::to_owned),
        }
    }

    #[test]
    fn only_claude_codes_own_version_line_counts() {
        assert_eq!(
            Version::parse("2.1.353 (Claude Code)\n"),
            Some(Version(2, 1, 353))
        );
        assert_eq!(
            Version::parse("2.2.0-beta.1 (Claude Code)"),
            Some(Version(2, 2, 0))
        );
        for other in [
            "",
            "claude 1.0.0",
            "2.1.353",
            "1.2.3 (Claude)",
            "x (Claude Code)",
        ] {
            assert_eq!(Version::parse(other), None, "{other}");
        }
        assert!(Version(2, 1, 9) < MINIMUM && Version(3, 0, 0) > MINIMUM);
    }

    #[test]
    fn a_run_sees_no_variable_that_picks_the_account() {
        let computer = computer(
            &[
                ("ANTHROPIC_API_KEY", "key"),
                ("ANTHROPIC_MODEL", "claude-opus-5-5"),
                ("ANTHROPIC_CONFIG_DIR", "/profiles"),
                ("CLAUDE_CONFIG_DIR", "/config"),
                ("CLAUDE_CODE_OAUTH_TOKEN", "token"),
                ("CLAUDE_CODE_USE_BEDROCK", "1"),
                ("CLAUDE_CODE_USE_VERTEX", ""),
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_EFFORT_LEVEL", "max"),
                ("MAX_THINKING_TOKENS", "64000"),
                ("HTTPS_PROXY", "http://proxy"),
                ("HOME", "/home/person"),
                ("PATH", "/bin"),
            ],
            None,
        );
        let command = Program::Here("/opt/claude/bin/claude".into()).command(
            &computer,
            [("CLAUDE_CODE_MAX_RETRIES", "2".into())],
            ["--version".into()],
        );
        let mut given: Vec<(String, String)> = command
            .as_std()
            .get_envs()
            .filter_map(|(name, value)| {
                Some((
                    name.to_string_lossy().into_owned(),
                    value?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        given.sort();
        let pairs: Vec<(&str, &str)> = given.iter().map(|(n, v)| (&**n, &**v)).collect();
        let path = std::env::join_paths(["/opt/claude/bin", "/bin"]).unwrap();
        assert_eq!(
            pairs,
            [
                ("ANTHROPIC_CONFIG_DIR", "/profiles"),
                ("CLAUDE_CODE_MAX_RETRIES", "2"),
                ("CLAUDE_CONFIG_DIR", "/config"),
                ("HOME", "/home/person"),
                ("HTTPS_PROXY", "http://proxy"),
                ("PATH", path.to_str().unwrap()),
            ]
        );
        assert_eq!(
            computer.ignored(),
            [
                "ANTHROPIC_API_KEY",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CODE_USE_BEDROCK"
            ]
        );
    }

    #[test]
    fn a_run_inside_wsl_gets_its_settings_there() {
        let computer = computer(&[("ANTHROPIC_API_KEY", "key")], None);
        let program = Program::Wsl {
            wsl: "wsl.exe".into(),
            program: "/home/person/.local/bin/claude".into(),
        };
        let command = program.command(
            &computer,
            [("DISABLE_AUTOUPDATER", "1".into())],
            ["auth".into(), "status".into()],
        );
        let command = command.as_std();
        let args: Vec<_> = command.get_args().map(OsStr::to_string_lossy).collect();
        assert_eq!(args[..3], ["--exec", "/bin/sh", "-c"]);
        assert_eq!(
            args[4..],
            [
                "sh",
                "DISABLE_AUTOUPDATER=1",
                "/home/person/.local/bin/claude",
                "auth",
                "status"
            ]
        );
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == "WSLENV" && value.is_none())
        );
        assert_eq!(program.to_string(), "WSL: /home/person/.local/bin/claude");
    }

    #[cfg(unix)]
    #[test]
    fn the_terminals_copy_comes_before_the_usual_places() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let install = |path: &str, mode: u32| {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
            file
        };
        let native = install("home/.local/bin/claude", 0o755);
        let node = install("home/.nvm/versions/node/v24.1.0/bin/claude", 0o755);
        let terminal = install("tools/claude", 0o755);
        install("broken/claude", 0o644);
        let path = format!(
            "relative:{0}/missing:{0}/broken:{0}/tools:{0}/home/.local/bin",
            dir.path().display()
        );
        let computer = computer(&[("PATH", &path)], Some(&dir.path().join("home")));
        let copies: Vec<PathBuf> = computer
            .copies()
            .into_iter()
            .filter(|file| file.starts_with(dir.path()))
            .collect();
        assert_eq!(copies, [terminal, native, node]);
    }

    #[test]
    fn npms_script_is_skipped_for_the_program_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("claude.cmd");
        assert_eq!(behind_npm(&script), None);
        let mut program = dir.path().join("node_modules");
        program.extend(["@anthropic-ai", "claude-code", "bin"]);
        std::fs::create_dir_all(&program).unwrap();
        program.push("claude.exe");
        std::fs::write(&program, "").unwrap();
        assert_eq!(behind_npm(&script), Some(program));
        assert_eq!(behind_npm(&dir.path().join("claude")), None);
    }
}
