//! Publish a completed job's reviewed artifacts, never an arbitrary directory.

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;
use moru_translate::JobDir;
use moru_web_client::{CancellationToken, DesktopToken, PackMetadata, WebClient};

#[derive(Args)]
pub struct PublishArgs {
    /// A completed translation job ID.
    job: String,
    /// Public modpack name. A local path is not published.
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
    let root = crate::glossary::data_dir(args.data_dir.as_deref())?.join("jobs");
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
    let metadata = PackMetadata {
        modpack_name: args.name,
        modpack_version: args.modpack_version,
        curseforge_id: args.curseforge_id,
        ..Default::default()
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let publication = rt
        .block_on(moru_runtime::publish_job(
            &job,
            metadata,
            &web,
            &CancellationToken::new(),
            None,
        ))
        .map_err(|error| error.to_string())?;
    // Rows still failed or pending were published in the source language.
    let mut printed = serde_json::json!(publication.receipt);
    printed["withheld_rows"] = publication.withheld_rows.into();
    crate::print_json(&printed);
    Ok(ExitCode::SUCCESS)
}
