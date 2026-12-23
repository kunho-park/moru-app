//! `moru glossary`: the per-pair user glossary, versioned vanilla rules,
//! term harvesting and mining, and the moru.gg snapshot sync.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use indexmap::IndexMap;
use moru_core::glossary::community::{self, HttpReply, MAX_SNAPSHOT_BYTES, SnapshotHttp};
use moru_core::glossary::harvest::{build_term_rules, collect_translated_terms};
use moru_core::glossary::miner::{DEFAULT_MAX_TERMS, DEFAULT_MIN_COUNT, mine_candidates};
use moru_core::glossary::{GlossaryStore, LangPair, TermOrigin, TermRule};
use moru_core::tm::{self, Tm};
use moru_translate::prompt::Name;
use serde_json::json;

use crate::print_json;

const DEFAULT_WEB: &str = "https://moru.gg";

/// The language pair and where moru keeps its per-user data.
#[derive(Args)]
pub struct PairArgs {
    /// Source Minecraft locale (e.g. en_us or tok).
    #[arg(long, default_value = "en_us")]
    pub source: String,
    /// Target Minecraft locale (e.g. ko_kr or tok).
    #[arg(long, default_value = "ko_kr")]
    pub target: String,
    /// moru's data directory; default `$MORU_DATA_DIR`, else the per-user
    /// data directory the sign-in state lives in.
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
}

pub(crate) fn data_dir(path: Option<&Path>) -> Result<PathBuf, String> {
    path.map_or_else(moru_runtime::default_data_dir, |p| Ok(p.to_owned()))
}

impl PairArgs {
    pub fn pair(&self) -> LangPair {
        LangPair::new(&self.source, &self.target)
    }

    pub fn data_dir(&self) -> Result<PathBuf, String> {
        data_dir(self.data_dir.as_deref())
    }

    pub fn store(&self) -> Result<GlossaryStore, String> {
        Ok(GlossaryStore::new(self.data_dir()?.join("glossaries")))
    }

    pub fn tm(&self) -> Result<Tm, String> {
        moru_runtime::open_memory(&self.data_dir()?)
    }
}

#[derive(Args)]
pub struct VanillaArgs {
    /// The Minecraft version to use; defaults to Mojang's latest stable release.
    #[arg(long)]
    minecraft_version: Option<String>,
    /// Do not contact Mojang; use the cache or bundled Minecraft 1.21.5 files.
    #[arg(long)]
    offline: bool,
}

#[derive(Subcommand)]
pub enum GlossaryCommand {
    /// List the stored rules of the pair.
    List {
        #[command(flatten)]
        pair: PairArgs,
        /// Only rows of this origin (vanilla, community, manual, extracted).
        #[arg(long)]
        origin: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Add a manual rule, or replace the one with the same source and scope.
    Add {
        source_term: String,
        target_term: String,
        /// Lang-key glob the rule is limited to (repeatable).
        #[arg(long = "scope")]
        scope: Vec<String>,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Remove the rule with this source and scope.
    Remove {
        source_term: String,
        #[arg(long = "scope")]
        scope: Vec<String>,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Drop the manual and extracted rows, keeping what the sync owns.
    Reset {
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Import a `source,target,key_scope,origin` CSV (rows upserted).
    Import {
        csv: PathBuf,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Export the pair's rules as CSV.
    Export {
        /// Write here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Show the glossary section one batch would be prompted with.
    Select {
        /// JSON file: `{key: source text}`.
        #[arg(long)]
        entries: PathBuf,
        /// Leave vanilla rules out.
        #[arg(long)]
        no_vanilla: bool,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        pair: PairArgs,
        #[command(flatten)]
        vanilla: VanillaArgs,
    },
    /// Derive vanilla rules from the game's language files.
    Vanilla {
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        pair: PairArgs,
        #[command(flatten)]
        vanilla: VanillaArgs,
    },
    /// Unanimous name terms from a mod's own source and target lang files
    /// (JSON); with --save they join the store as extracted rows.
    Harvest {
        source_file: PathBuf,
        target_file: PathBuf,
        #[arg(long)]
        save: bool,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Ranked term candidates from `{key: source text}` (JSON).
    Mine {
        #[arg(long)]
        entries: PathBuf,
        #[arg(long, default_value_t = DEFAULT_MAX_TERMS)]
        max: usize,
        #[arg(long, default_value_t = DEFAULT_MIN_COUNT)]
        min_count: usize,
        #[command(flatten)]
        pair: PairArgs,
    },
    /// Pull moru.gg's glossary snapshot (and, for English sources, the
    /// shared TM snapshot) for the pair.
    Sync {
        #[arg(long, default_value = DEFAULT_WEB)]
        web: String,
        /// Download even when the published version was merged before.
        #[arg(long)]
        force: bool,
        #[command(flatten)]
        pair: PairArgs,
    },
}

pub fn run(command: GlossaryCommand) -> Result<ExitCode, String> {
    match command {
        GlossaryCommand::List { pair, origin, json } => list(&pair, origin.as_deref(), json),
        GlossaryCommand::Add {
            source_term,
            target_term,
            scope,
            pair,
        } => {
            let rule =
                TermRule::new(source_term, target_term, TermOrigin::Manual).with_scope(scope);
            let replaced = pair
                .store()?
                .upsert(&pair.pair(), rule)
                .map_err(|e| e.to_string())?;
            println!("{}", if replaced { "replaced" } else { "added" });
            Ok(ExitCode::SUCCESS)
        }
        GlossaryCommand::Remove {
            source_term,
            scope,
            pair,
        } => {
            let removed = pair
                .store()?
                .remove(&pair.pair(), &source_term, &scope)
                .map_err(|e| e.to_string())?;
            println!("{}", if removed { "removed" } else { "no such rule" });
            Ok(if removed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        GlossaryCommand::Reset { pair } => {
            let removed = pair
                .store()?
                .reset(&pair.pair())
                .map_err(|e| e.to_string())?;
            println!("removed {removed} manual/extracted rows");
            Ok(ExitCode::SUCCESS)
        }
        GlossaryCommand::Import { csv, pair } => {
            let text = read_text(&csv)?;
            let imported = pair
                .store()?
                .import_csv(&pair.pair(), &text)
                .map_err(|e| e.to_string())?;
            println!("imported {imported} rows");
            Ok(ExitCode::SUCCESS)
        }
        GlossaryCommand::Export { out, pair } => {
            let text = pair.store()?.export_csv(&pair.pair());
            write_or_print(out.as_deref(), &text)
        }
        GlossaryCommand::Select {
            entries,
            no_vanilla,
            json,
            pair,
            vanilla,
        } => select(&pair, &entries, !no_vanilla, &vanilla, json),
        GlossaryCommand::Vanilla {
            json,
            pair,
            vanilla,
        } => vanilla_rules(&pair, &vanilla, json),
        GlossaryCommand::Harvest {
            source_file,
            target_file,
            save,
            pair,
        } => harvest(&pair, &source_file, &target_file, save),
        GlossaryCommand::Mine {
            entries,
            max,
            min_count,
            pair,
        } => mine(&pair, &entries, max, min_count),
        GlossaryCommand::Sync { web, force, pair } => sync(&pair, &web, force, None),
    }
}

/// A manifest can point to a second HTTP origin. Only trust moru's public
/// object store for moru.gg; a local QA manifest may refer only to its own origin.
pub(crate) fn run_desktop(command: GlossaryCommand) -> Result<ExitCode, String> {
    match command {
        GlossaryCommand::Sync { web, force, pair } => {
            let origin = reqwest::Url::parse(&web).map_err(|_| "Invalid snapshot origin.")?;
            let local = origin.scheme() == "http"
                && origin.host_str() == Some("127.0.0.1")
                && origin.port().is_some();
            if !(local || origin.as_str() == "https://moru.gg/")
                || origin.path() != "/"
                || !origin.username().is_empty()
                || origin.password().is_some()
                || origin.query().is_some()
                || origin.fragment().is_some()
            {
                return Err("Select the configured moru snapshot origin.".into());
            }
            sync(&pair, &web, force, Some(origin))
        }
        other => run(other),
    }
}

/// Whether a manifest served by `origin` may point a desktop sync at `requested`.
pub fn snapshot_url_allowed(origin: &reqwest::Url, requested: &reqwest::Url) -> bool {
    requested.username().is_empty()
        && requested.password().is_none()
        && requested.fragment().is_none()
        && (requested.origin() == origin.origin()
            || (origin.as_str() == "https://moru.gg/"
                && requested.scheme() == "https"
                && requested.host_str() == Some("db.2odk.com")
                && requested.port().is_none()))
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn read_entries(path: &Path) -> Result<IndexMap<String, String>, String> {
    serde_json::from_str(&read_text(path)?)
        .map_err(|error| format!("{}: expected {{key: text}}: {error}", path.display()))
}

fn write_or_print(out: Option<&Path>, text: &str) -> Result<ExitCode, String> {
    match out {
        Some(path) => {
            fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))?
        }
        None => println!("{text}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn rule_line(rule: &TermRule) -> String {
    let scope = if rule.key_scope.is_empty() {
        String::new()
    } else {
        format!("  [{}]", rule.key_scope.join(", "))
    };
    format!(
        "{:<10} {} → {}{scope}",
        rule.origin.as_str(),
        rule.source,
        rule.target
    )
}

fn list(args: &PairArgs, origin: Option<&str>, json: bool) -> Result<ExitCode, String> {
    let wanted = origin.map(TermOrigin::parse_lenient);
    let rules: Vec<TermRule> = args
        .store()?
        .load(&args.pair())
        .into_iter()
        .filter(|rule| wanted.is_none_or(|origin| rule.origin == origin))
        .collect();
    if json {
        print_json(&json!(rules));
    } else {
        for rule in &rules {
            println!("{}", rule_line(rule));
        }
        eprintln!("{} rules ({})", rules.len(), args.pair());
    }
    Ok(ExitCode::SUCCESS)
}

fn select(
    args: &PairArgs,
    entries: &Path,
    with_vanilla: bool,
    vanilla: &VanillaArgs,
    json: bool,
) -> Result<ExitCode, String> {
    let entries = read_entries(entries)?;
    let run = if with_vanilla {
        moru_runtime::run_glossary(
            &args.data_dir()?,
            &args.pair(),
            vanilla.minecraft_version.as_deref(),
            vanilla.offline,
        )?
        .0
    } else {
        args.store()?.run_glossary(&args.pair(), false)
    };
    let picked = run.terms_for(&run.pair, &entries);
    if json {
        print_json(&json!(picked));
    } else {
        let names: Vec<Name<'_>> = picked
            .iter()
            .map(|rule| Name {
                rule,
                kind: None,
                sure: true,
            })
            .collect();
        print!("{}", moru_translate::prompt::names(&names));
    }
    Ok(ExitCode::SUCCESS)
}

fn vanilla_rules(args: &PairArgs, vanilla: &VanillaArgs, json: bool) -> Result<ExitCode, String> {
    let pair = args.pair();
    let resolved = moru_runtime::assets::resolve(
        &args.data_dir()?,
        &pair,
        vanilla.minecraft_version.as_deref(),
        vanilla.offline,
    )
    .map_err(|error| error.to_string())?;
    if let Some(notice) = resolved.notice {
        eprintln!("warning: {notice}");
    }
    let rules = resolved.rules;
    if json {
        print_json(&json!(*rules));
    } else {
        let scoped = rules
            .iter()
            .filter(|rule| !rule.key_scope.is_empty())
            .count();
        println!(
            "{pair}: {} rules ({scoped} key-scoped) from Minecraft {}",
            rules.len(),
            resolved.version
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn harvest(args: &PairArgs, source: &Path, target: &Path, save: bool) -> Result<ExitCode, String> {
    let pair = args.pair();
    let store = args.store()?;
    let known: Vec<TermRule> = store.load(&pair);
    let terms =
        collect_translated_terms(&pair.target, &read_entries(source)?, &read_entries(target)?);
    let rules = build_term_rules(terms, known.iter().map(|rule| rule.source.as_str()));
    for rule in &rules {
        println!("{}", rule_line(rule));
    }
    if save {
        let added = store
            .merge_extracted(
                &pair,
                rules
                    .iter()
                    .map(|rule| (rule.source.as_str(), rule.target.as_str())),
            )
            .map_err(|e| e.to_string())?;
        eprintln!("{added} extracted rows added to {pair}");
    } else {
        eprintln!("{} terms", rules.len());
    }
    Ok(ExitCode::SUCCESS)
}

fn mine(args: &PairArgs, entries: &Path, max: usize, min_count: usize) -> Result<ExitCode, String> {
    let pair = args.pair();
    let known = args.store()?.run_glossary(&pair, true);
    let candidates = mine_candidates(
        &read_entries(entries)?,
        known.rules().iter().map(|rule| rule.source.as_str()),
        Some(max),
        min_count,
    );
    for candidate in &candidates {
        println!("{}", candidate.as_line());
    }
    Ok(ExitCode::SUCCESS)
}

fn sync(
    args: &PairArgs,
    web: &str,
    force: bool,
    origin: Option<reqwest::Url>,
) -> Result<ExitCode, String> {
    let pair = args.pair();
    let store = args.store()?;
    let memory = args.tm()?;
    if force {
        for key in [
            tm::glossary_version_meta(&pair),
            tm::shared_version_meta(&pair),
        ] {
            memory.set_meta(&key, "").map_err(|e| e.to_string())?;
        }
    }
    let http = ReqwestHttp::new(origin)?;
    let report =
        community::sync(&http, web, &pair, &store, &memory).map_err(|error| error.to_string())?;
    let describe = |name: &str, kind: &Option<community::KindReport>| match kind {
        None => println!("{name}: nothing published for {pair}"),
        Some(kind) if kind.updated => {
            println!("{name}: {} merged ({} rows)", kind.version, kind.merged)
        }
        Some(kind) => println!("{name}: {} already merged", kind.version),
    };
    describe("glossary", &report.glossary);
    if pair.source == community::DEFAULT_SOURCE {
        describe("tm", &report.tm);
    }
    Ok(ExitCode::SUCCESS)
}

/// The snapshot GETs over reqwest, one request at a time.
struct ReqwestHttp {
    client: reqwest::Client,
    runtime: tokio::runtime::Runtime,
    origin: Option<reqwest::Url>,
}

impl ReqwestHttp {
    fn new(origin: Option<reqwest::Url>) -> Result<Self, String> {
        let mut client = reqwest::Client::builder()
            .user_agent(concat!("moru/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(30));
        if origin.is_some() {
            client = client
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none());
        }
        let client = client.build().map_err(|error| error.to_string())?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("starting the async runtime: {error}"))?;
        Ok(ReqwestHttp {
            client,
            runtime,
            origin,
        })
    }
}

impl SnapshotHttp for ReqwestHttp {
    fn get(&self, url: &str) -> Result<HttpReply, String> {
        if let Some(origin) = &self.origin
            && !reqwest::Url::parse(url)
                .is_ok_and(|requested| snapshot_url_allowed(origin, &requested))
        {
            return Err("The manifest pointed outside the approved snapshot origins.".into());
        }
        self.runtime.block_on(async {
            let mut response = self
                .client
                .get(url)
                .send()
                .await
                .map_err(|error| error.to_string())?;
            let status = response.status().as_u16();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
                if body.len() + chunk.len() > MAX_SNAPSHOT_BYTES {
                    return Err("response exceeds the snapshot size cap".to_owned());
                }
                body.extend_from_slice(&chunk);
            }
            Ok(HttpReply { status, body })
        })
    }
}

#[cfg(test)]
mod desktop_snapshots {
    use super::*;
    #[test]
    fn a_manifest_cannot_redirect_a_desktop_sync_to_another_service() {
        let local = reqwest::Url::parse("http://127.0.0.1:4194").unwrap();
        let public = reqwest::Url::parse(DEFAULT_WEB).unwrap();
        let allows = |base: &reqwest::Url, url: &str| {
            snapshot_url_allowed(base, &reqwest::Url::parse(url).unwrap())
        };
        assert!(allows(&local, "http://127.0.0.1:4194/data/snapshot.gz"));
        assert!(!allows(&local, "http://127.0.0.1:5190/data/snapshot.gz"));
        assert!(!allows(&local, "https://db.2odk.com/data/snapshot.gz"));
        assert!(allows(&public, "https://db.2odk.com/data/snapshot.gz"));
        assert!(!allows(&public, "http://db.2odk.com/data/snapshot.gz"));
        assert!(!allows(
            &public,
            "https://login@db.2odk.com/data/snapshot.gz"
        ));
    }
}
