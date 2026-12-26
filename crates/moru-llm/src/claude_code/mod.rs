//! Claude through the person's own Claude Code.
//!
//! Anthropic lets a Claude plan be used by its own programs only, so moru runs
//! the installed `claude` for each answer (`claude -p`, no tools, no settings,
//! no session) and reads the JSON it documents. The program signs in, keeps
//! and renews its sign-in and talks to Anthropic; moru never sees a token and
//! never opens the program's files.
//!
//! Whoever signed in pays. A plan has its limits; a Console sign-in, and
//! perhaps an enterprise's, is billed for every answer ([`Pays`]).

mod account;
mod process;
mod program;
#[cfg(all(test, unix))]
mod runs;
mod turn;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;

pub use account::{Account, INSTALL_PAGE, Pays, Status, Trouble};
pub use process::{MOST_AT_ONCE, stop_all};
pub use program::{MINIMUM, Version};
pub(crate) use turn::{OVERHEAD_TOKENS, Seat, build, drive};
pub use turn::{Refusal, refusal};

use crate::catalog::{InputKind, Model, ModelCost, Protocol, catalog};
use crate::client::Client;
use program::{Computer, Program};

pub const PROVIDER: &str = "claude-code";

/// The first run after an update may unpack itself.
const VERSION_LIMIT: Duration = Duration::from_secs(20);
/// Asking who is signed in may renew the sign-in on the way.
const STATUS_LIMIT: Duration = Duration::from_secs(30);
const LOGIN_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How long an answer about the account holds while work goes on.
const HOLDS: Duration = Duration::from_secs(60);

/// Which Claude Code to run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Pick {
    /// The terminal's, or the one in a usual place.
    #[default]
    Installed,
    Program(PathBuf),
    /// The one in the default Linux distribution of a Windows computer.
    /// Asking for it starts that distribution.
    Wsl,
}

/// The person's Claude Code. Cheap to clone; clones share everything.
#[derive(Clone)]
pub struct ClaudeCode(Arc<Inner>);

struct Inner {
    computer: Computer,
    pick: Pick,
    /// moru's own folder for its runs.
    work: PathBuf,
    /// The last look, and when it was taken.
    last: Mutex<Option<(Instant, Found)>>,
    /// When the plan's allowance opens again (Unix ms), once answers began to
    /// cost money beyond it.
    reopens_ms: AtomicU64,
}

#[derive(Clone)]
struct Found {
    program: Option<Program>,
    status: Status,
}

impl ClaudeCode {
    /// `work` is a folder of moru's own that it may fill and empty.
    pub fn new(work: impl Into<PathBuf>, pick: Pick) -> ClaudeCode {
        ClaudeCode::on(Computer::this(), work.into(), pick)
    }

    /// With this environment and home directory in place of the process's.
    pub fn with_environment(
        work: impl Into<PathBuf>,
        pick: Pick,
        vars: Vec<(OsString, OsString)>,
        home: Option<PathBuf>,
    ) -> ClaudeCode {
        ClaudeCode::on(Computer { vars, home }, work.into(), pick)
    }

    /// Another one on the same computer.
    pub fn instead(&self, pick: Pick) -> ClaudeCode {
        ClaudeCode::on(self.0.computer.clone(), self.0.work.clone(), pick)
    }

    fn on(computer: Computer, work: PathBuf, pick: Pick) -> ClaudeCode {
        ClaudeCode(Arc::new(Inner {
            computer,
            pick,
            work,
            last: Mutex::new(None),
            reopens_ms: AtomicU64::new(0),
        }))
    }

    /// Looks for the program and asks it who is signed in, now.
    pub async fn status(&self) -> Status {
        self.look(Instant::now()).await.status
    }

    /// The last look when it was only just taken, else a new one.
    pub async fn recent_status(&self) -> Status {
        self.look(lately()).await.status
    }

    /// [`ClaudeCode::status`] for code that is not async, wherever it runs.
    pub fn status_blocking(&self) -> Status {
        std::thread::scope(|scope| {
            let look = scope.spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map(|runtime| runtime.block_on(self.status()))
            });
            match look.join() {
                Ok(Ok(status)) => status,
                Ok(Err(error)) => Status::failed(error.to_string()),
                Err(_) => Status::failed("it could not be asked".into()),
            }
        })
    }

    /// Signs in with `claude auth login`, which opens the browser and waits
    /// for it. Dropping the future gives the sign-in up.
    pub async fn login(&self) -> Status {
        let found = self.look(Instant::now()).await;
        let (Some(program), Ok(_) | Err(Trouble::SignedOut)) =
            (&found.program, &found.status.account)
        else {
            return found.status;
        };
        let login = program.command(
            &self.0.computer,
            [("DISABLE_AUTOUPDATER", "1".into())],
            ["auth".into(), "login".into()],
        );
        let failed = match process::run(login, LOGIN_LIMIT).await {
            Ok(printed) if printed.status.success() => return self.status().await,
            Ok(printed) => last_line(&printed.error)
                .or_else(|| last_line(&printed.out))
                .unwrap_or("the sign-in did not finish")
                .to_owned(),
            Err(error) => error.to_string(),
        };
        Status {
            account: Err(Trouble::Failed(failed)),
            ..found.status
        }
    }

    /// A client for `model` that `account` pays for. It stops when Claude
    /// Code is signed in to another one.
    pub fn client(&self, mut model: Model, account: Account) -> Client {
        if account.pays == Pays::Plan {
            model.cost = ModelCost::default();
        }
        Client::for_claude_code(
            model,
            Seat {
                code: self.clone(),
                account,
            },
        )
    }

    /// The last look, or a new one when it was taken before `since`. One look
    /// at a time: whoever waited for it takes its answer. It runs to its end
    /// whoever still waits, since the program may be renewing the sign-in.
    async fn look(&self, since: Instant) -> Found {
        let this = self.clone();
        let look = tokio::spawn(async move {
            let mut last = this.0.last.lock().await;
            if let Some((at, found)) = &*last
                && *at >= since
            {
                return found.clone();
            }
            let found = this.look_now().await;
            *last = Some((Instant::now(), found.clone()));
            found
        });
        look.await.unwrap_or_else(|error| Found {
            program: None,
            status: Status::failed(error.to_string()),
        })
    }

    async fn look_now(&self) -> Found {
        turn::sweep(&self.0.work);
        let mut status = Status {
            program: None,
            version: None,
            ignored: self.0.computer.ignored(),
            account: Err(Trouble::NotInstalled),
        };
        let Some((program, version)) = self.find().await else {
            return Found {
                program: None,
                status,
            };
        };
        status.program = Some(program.to_string());
        status.account = match version {
            Ok(version) => {
                status.version = Some(version);
                if version < MINIMUM {
                    Err(Trouble::TooOld(Some(version)))
                } else {
                    self.account(&program).await
                }
            }
            Err(error) => Err(Trouble::Failed(error)),
        };
        Found {
            program: Some(program),
            status,
        }
    }

    /// The first copy that is recent enough, else the most recent one, else
    /// one that does not run.
    async fn find(&self) -> Option<(Program, Result<Version, String>)> {
        let copies = match &self.0.pick {
            Pick::Installed => self
                .0
                .computer
                .copies()
                .into_iter()
                .map(Program::Here)
                .collect(),
            Pick::Program(path) => program::runnable(path)
                .map(Program::Here)
                .into_iter()
                .collect(),
            Pick::Wsl => self.in_wsl().await.into_iter().collect::<Vec<_>>(),
        };
        let mut best: Option<(Program, Result<Version, String>)> = None;
        for copy in copies {
            let version = self.version(&copy).await;
            if version.as_ref().is_ok_and(|version| *version >= MINIMUM) {
                return Some((copy, version));
            }
            let better = match (&best, &version) {
                (None, _) => true,
                (Some((_, Ok(known))), Ok(version)) => version > known,
                (Some((_, Err(_))), Ok(_)) => true,
                (Some(_), Err(_)) => false,
            };
            if better {
                best = Some((copy, version));
            }
        }
        best
    }

    /// The `claude` a login shell finds in the default distribution.
    async fn in_wsl(&self) -> Option<Program> {
        let wsl = program::wsl_of(&self.0.computer)?;
        let mut ask = tokio::process::Command::new(&wsl);
        ask.args(["--exec", "/bin/sh", "-lc", "command -v claude"]);
        let printed = process::run(ask, STATUS_LIMIT).await.ok()?;
        let program = last_line(&printed.out).filter(|path| path.starts_with('/'))?;
        Some(Program::Wsl {
            wsl,
            program: program.to_owned(),
        })
    }

    async fn version(&self, program: &Program) -> Result<Version, String> {
        let command = program.command(&self.0.computer, [], ["--version".into()]);
        let printed = process::run(command, VERSION_LIMIT)
            .await
            .map_err(|error| error.to_string())?;
        Version::parse(&printed.out).ok_or_else(|| {
            last_line(&printed.error)
                .unwrap_or("this program is not Claude Code")
                .to_owned()
        })
    }

    async fn account(&self, program: &Program) -> Result<Account, Trouble> {
        // The same view a turn has: a helper or a key in the person's
        // settings does not count there either.
        let ask = |readable: &'static str| {
            let args = ["--setting-sources", "", "auth", "status", readable];
            let command = program.command(
                &self.0.computer,
                [("DISABLE_AUTOUPDATER", "1".into())],
                args.map(OsString::from),
            );
            process::run(command, STATUS_LIMIT)
        };
        let printed = ask("--json")
            .await
            .map_err(|error| Trouble::Failed(error.to_string()))?;
        let mut account = match Account::read(&printed.out) {
            Ok(Some(account)) => account,
            Ok(None) => return Err(Trouble::SignedOut),
            Err(trouble) => {
                return Err(match last_line(&printed.error) {
                    Some(error) => Trouble::Failed(error.to_owned()),
                    None => trouble,
                });
            }
        };
        if account.pays == Pays::Usage
            && account.organization.is_none()
            && let Ok(printed) = ask("--text").await
        {
            account.read_names(&printed.out);
        }
        Ok(account)
    }

    /// The program to run for `account`, as long as it is still the one
    /// signed in.
    async fn program_of(&self, account: &Account) -> Result<Program, Trouble> {
        let found = self.look(lately()).await;
        let current = found.status.account?;
        if !current.is(account) {
            return Err(Trouble::Switched);
        }
        found.program.ok_or(Trouble::NotInstalled)
    }

    fn work(&self) -> &Path {
        &self.0.work
    }

    /// Answers cost money beyond the plan until `reopens_ms`.
    fn plan_ran_out(&self, reopens_ms: u64) {
        self.0.reopens_ms.store(reopens_ms, Ordering::Release);
    }

    /// How long until the plan's allowance opens again, in ms.
    fn plan_reopens_in(&self) -> Option<u64> {
        self.0
            .reopens_ms
            .load(Ordering::Acquire)
            .checked_sub(crate::auth::now_ms())
            .filter(|wait| *wait > 0)
    }
}

/// A look taken since then still holds.
fn lately() -> Instant {
    let now = Instant::now();
    now.checked_sub(HOLDS).unwrap_or(now)
}

fn last_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).rfind(|line| !line.is_empty())
}

/// The families moru offers, the quickest first.
const FAMILIES: [&str; 3] = ["haiku", "sonnet", "opus"];

/// The newest model of each family, as Claude Code runs it.
static NEWEST: LazyLock<Vec<Model>> = LazyLock::new(|| {
    let listed = catalog()
        .models(crate::auth::rules::ANTHROPIC)
        .unwrap_or_default();
    FAMILIES
        .iter()
        .filter_map(|family| {
            let (_, id) = listed
                .iter()
                .filter_map(|model| Some((release(family, &model.id)?, &model.id)))
                .max()?;
            model(id)
        })
        .collect()
});

/// `claude-haiku-5-5` of `haiku` is release 5.5. Dated names and other shapes
/// are copies of one that is listed.
fn release(family: &str, id: &str) -> Option<(u32, u32)> {
    let numbers = id
        .strip_prefix("claude-")?
        .strip_prefix(family)?
        .strip_prefix('-')?;
    let mut parts = numbers.split('-').map(|part| part.parse().ok());
    let release = (parts.next()??, parts.next().unwrap_or(Some(0))?);
    (parts.next().is_none() && release.1 < 1_000).then_some(release)
}

/// The models to choose from, the quickest first.
pub fn models() -> &'static [Model] {
    &NEWEST
}

/// The model `name` means: a full name, or `haiku`, `sonnet` or `opus` for the
/// newest one moru knows of that family. The full name says exactly what
/// answered, so it is what gets written down. A Claude moru has never heard of
/// goes to Claude Code as it is, without a price.
pub fn model(name: &str) -> Option<Model> {
    if let Some(family) = FAMILIES.iter().position(|family| *family == name) {
        return NEWEST.get(family).cloned();
    }
    let known = catalog().model(crate::auth::rules::ANTHROPIC, name);
    let mut model = match known {
        Some(known) => Model {
            provider: PROVIDER.to_owned(),
            protocol: Protocol::ClaudeCode,
            base_url: String::new(),
            headers: Default::default(),
            compat: Default::default(),
            ..known.clone()
        },
        None if name.starts_with("claude-") => {
            Model::unlisted(PROVIDER, name, Protocol::ClaudeCode, "")
        }
        None => return None,
    };
    // Older models think by a token budget, which Claude Code sets itself.
    if !model
        .thinking
        .as_ref()
        .is_some_and(|thinking| thinking.mode_is("anthropic-adaptive"))
    {
        model.thinking = None;
        model.reasoning = false;
    }
    model.input = vec![InputKind::Text, InputKind::Image];
    model.supports_tools = Some(false);
    Some(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_family_means_its_newest_model_by_its_full_name() {
        let ids: Vec<&str> = models().iter().map(|model| &*model.id).collect();
        assert_eq!(
            ids,
            ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"]
        );
        for (family, id) in FAMILIES.iter().zip(ids) {
            assert_eq!(model(family).unwrap().id, id);
        }
        let haiku = model("haiku").unwrap();
        assert_eq!(haiku.provider, PROVIDER);
        assert_eq!(haiku.supports_tools, Some(false));
        assert!(haiku.accepts_images());
        let api = catalog().model("anthropic", "claude-haiku-5-5").unwrap();
        assert_eq!(haiku.cost, api.cost);
        assert_eq!(haiku.max_tokens, api.max_tokens);
        assert_eq!(
            haiku.configurable_efforts().collect::<Vec<_>>(),
            haiku.efforts()
        );
        assert!(!haiku.efforts().is_empty());
    }

    #[test]
    fn full_names_go_through_and_other_words_do_not() {
        assert!(model("claude-sonnet-4-5").unwrap().efforts().is_empty());
        let new = model("claude-haiku-9").unwrap();
        assert_eq!(
            (new.id.as_str(), &new.cost),
            ("claude-haiku-9", &ModelCost::default())
        );
        for name in ["", "best", "gpt-6-luna", "--model"] {
            assert!(model(name).is_none(), "{name}");
        }
    }

    #[test]
    fn releases_are_ordered_by_number() {
        assert_eq!(release("haiku", "claude-haiku-5-5"), Some((5, 5)));
        assert_eq!(release("opus", "claude-opus-10"), Some((10, 0)));
        assert_eq!(release("haiku", "claude-haiku-4-5-20251001"), None);
        assert_eq!(release("sonnet", "claude-sonnet-4-20250514"), None);
        assert_eq!(release("opus", "claude-haiku-5-5"), None);
    }
}
