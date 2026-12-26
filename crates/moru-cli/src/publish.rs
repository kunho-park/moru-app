//! Publish a completed job's reviewed translation, never an arbitrary
//! directory; a map's goes up without the map.

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;
use moru_runtime::PackName;
use moru_runtime::pictures::FontShelf;
use moru_translate::JobDir;
use moru_web_client::{CancellationToken, DesktopToken, PackMetadata, WebClient};

#[derive(Args)]
pub struct PublishArgs {
    /// A completed translation job ID.
    job: String,
    /// The modpack's or the map's public name. A local path is not published.
    #[arg(long)]
    name: String,
    #[arg(long)]
    modpack_version: Option<String>,
    #[arg(long)]
    curseforge_id: Option<u32>,
    #[arg(long, default_value = "https://moru.gg")]
    web: String,
    /// Read a moru desktop API token from stdin (anonymous otherwise).
    #[arg(long)]
    token_stdin: bool,
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

pub fn run(args: PublishArgs) -> Result<ExitCode, String> {
    let data = crate::glossary::data_dir(args.data_dir.as_deref())?;
    let root = data.join("jobs");
    let job = JobDir::open(&root, &args.job).map_err(|e| e.to_string())?;
    let token = if args.token_stdin {
        let mut value = String::new();
        io::stdin()
            .lock()
            .read_line(&mut value)
            .map_err(|e| e.to_string())?;
        Some(DesktopToken::new(value.trim_end()).map_err(|e| e.to_string())?)
    } else {
        None
    };
    let web =
        WebClient::new(&args.web, env!("CARGO_PKG_VERSION"), token).map_err(|e| e.to_string())?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let cancel = CancellationToken::new();
    let (mut printed, withheld) = if job.record.options.map {
        let map = PackName {
            name: args.name,
            version: args.modpack_version,
        };
        let done = rt
            .block_on(moru_runtime::publish_map(
                &job,
                FontShelf::of(&data),
                map,
                &web,
                &cancel,
            ))
            .map_err(|error| error.to_string())?;
        (serde_json::json!(done.receipt), done.withheld)
    } else {
        let metadata = PackMetadata {
            modpack_name: args.name,
            modpack_version: args.modpack_version,
            curseforge_id: args.curseforge_id,
            ..Default::default()
        };
        let done = rt
            .block_on(moru_runtime::publish_job(
                &job,
                FontShelf::of(&data),
                metadata,
                &web,
                &cancel,
                None,
            ))
            .map_err(|error| error.to_string())?;
        (serde_json::json!(done.receipt), done.withheld)
    };
    crate::print_withheld(&withheld);
    printed["withheld_rows"] = withheld.count().into();
    crate::print_json(&printed);
    Ok(ExitCode::SUCCESS)
}
