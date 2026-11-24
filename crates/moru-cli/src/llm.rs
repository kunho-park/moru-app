//! `moru llm`: the model catalog and a one-shot chat.

use std::io::Write;
use std::process::ExitCode;

use clap::Subcommand;
use moru_llm::registry::{self, ProviderInfo};
use moru_llm::{Effort, Event, Message, Request, UserContent, catalog};

#[derive(Subcommand)]
pub enum LlmCommand {
    /// List models from the bundled catalog.
    Models {
        /// Only this provider's models (`deepseek`, `openrouter`, `ollama`, …).
        #[arg(long)]
        provider: Option<String>,
    },
    /// List providers: protocol, API-key variables, model count.
    Providers,
    /// Stream one reply from a model. Talks to the provider: paid models bill
    /// the key in the provider's environment variable, else the key or login
    /// stored with `moru auth login`.
    Chat {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        model: String,
        prompt: String,
        /// System prompt.
        #[arg(long)]
        system: Option<String>,
        /// Reasoning effort: minimal, low, medium, high, xhigh, max.
        #[arg(long)]
        reasoning: Option<Effort>,
        #[arg(long)]
        max_tokens: Option<u64>,
        /// Server to talk to instead of the catalog's (local servers, proxies,
        /// the `custom` provider).
        #[arg(long)]
        base_url: Option<String>,
    },
}

pub fn run(command: LlmCommand) -> Result<ExitCode, String> {
    match command {
        LlmCommand::Models { provider } => models(provider.as_deref()),
        LlmCommand::Providers => {
            providers();
            Ok(ExitCode::SUCCESS)
        }
        LlmCommand::Chat {
            provider,
            model,
            prompt,
            system,
            reasoning,
            max_tokens,
            base_url,
        } => chat(ChatArgs {
            provider,
            model,
            prompt,
            system,
            reasoning,
            max_tokens,
            base_url,
        }),
    }
}

fn price(value: f64) -> String {
    if value == 0.0 {
        "-".into()
    } else {
        format!("{value}")
    }
}

fn tokens(value: Option<u64>) -> String {
    match value {
        Some(value) if value >= 1_000_000 && value % 1_000_000 == 0 => {
            format!("{}M", value / 1_000_000)
        }
        Some(value) if value >= 1_000 => format!("{}K", value / 1_000),
        Some(value) => value.to_string(),
        None => "?".into(),
    }
}

fn models(provider: Option<&str>) -> Result<ExitCode, String> {
    let catalog = catalog();
    let ids: Vec<String> = match provider {
        Some(id) => {
            if catalog.models(id).is_none() {
                let known = registry::providers().into_iter().find(|info| info.id == id);
                return match known {
                    Some(info) => {
                        println!(
                            "{id} has no bundled models: it serves whatever {} has loaded; pass any model id to `moru llm chat`.",
                            info.base_url.as_deref().unwrap_or("the server")
                        );
                        Ok(ExitCode::SUCCESS)
                    }
                    None => Err(format!("unknown provider `{id}`; see `moru llm providers`")),
                };
            }
            vec![id.to_owned()]
        }
        None => catalog.provider_ids().map(str::to_owned).collect(),
    };
    println!(
        "{:<56} {:<24} {:>6} {:>6} {:>9} {:>9} {:>9} {:>9}  reasoning",
        "provider/model", "protocol", "ctx", "out", "$in/M", "$out/M", "$cache/M", "$write/M"
    );
    for id in ids {
        for model in catalog
            .models(&id)
            .unwrap_or_default()
            .iter()
            .filter(|m| m.is_chat())
        {
            let rates = moru_llm::cost::effective_token_cost(&model.cost, None);
            let efforts: Vec<&str> = model
                .efforts()
                .iter()
                .map(|effort| effort.as_str())
                .collect();
            let reasoning = if !model.reasoning {
                "-".to_owned()
            } else if efforts.is_empty() {
                "yes".to_owned()
            } else {
                efforts.join(",")
            };
            let images = if model.accepts_images() {
                " +image"
            } else {
                ""
            };
            println!(
                "{:<56} {:<24} {:>6} {:>6} {:>9} {:>9} {:>9} {:>9}  {reasoning}{images}",
                format!("{}/{}", model.provider, model.id),
                model.protocol.as_str(),
                tokens(model.context_window),
                tokens(model.max_tokens),
                price(rates.input),
                price(rates.output),
                price(rates.cache_read),
                price(rates.cache_write),
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn providers() {
    println!(
        "{:<26} {:<24} {:>7}  {:<8} env",
        "provider", "protocol", "models", "key"
    );
    for ProviderInfo {
        id,
        protocol,
        env_vars,
        keyless,
        model_count,
        ..
    } in registry::providers()
    {
        println!(
            "{:<26} {:<24} {:>7}  {:<8} {}",
            id,
            protocol.as_ref().map_or("?", |protocol| protocol.as_str()),
            model_count,
            if keyless { "optional" } else { "required" },
            env_vars.join(" ")
        );
    }
}

struct ChatArgs {
    provider: String,
    model: String,
    prompt: String,
    system: Option<String>,
    reasoning: Option<Effort>,
    max_tokens: Option<u64>,
    base_url: Option<String>,
}

fn chat(args: ChatArgs) -> Result<ExitCode, String> {
    let mut builder = moru_llm::client(&args.provider, &args.model);
    if let Some(url) = args.base_url {
        builder = builder.base_url(url);
    }
    // Without a key in the environment, stored keys and logins are next.
    let store = moru_llm::AuthStore::open().ok();
    if let Some(store) = &store {
        builder = builder.auth(store);
    }
    let client = builder.build().map_err(|error| error.to_string())?;
    let request = Request {
        system: args.system.into_iter().collect(),
        messages: vec![Message::User(UserContent::Text(args.prompt))],
        reasoning: args.reasoning,
        max_tokens: args.max_tokens,
        ..Request::default()
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("starting the async runtime: {error}"))?;
    runtime.block_on(async move {
        let mut stream = client.stream(&request);
        let mut stdout = std::io::stdout();
        let mut stderr = std::io::stderr();
        while let Some(event) = stream.next().await {
            match event {
                Event::ThinkingDelta { delta, .. } => {
                    let _ = write!(stderr, "{delta}");
                    let _ = stderr.flush();
                }
                Event::ThinkingEnd { .. } => {
                    let _ = writeln!(stderr);
                }
                Event::TextDelta { delta, .. } => {
                    let _ = write!(stdout, "{delta}");
                    let _ = stdout.flush();
                }
                Event::ToolCallEnd { tool_call, .. } => {
                    let _ = writeln!(stderr, "[tool call {}]", tool_call.name);
                }
                Event::Done { message, reason } => {
                    let usage = &message.usage;
                    let _ = writeln!(stdout);
                    let _ = writeln!(
                        stderr,
                        "[{}] {} in + {} cached + {} written, {} out, ${:.6}",
                        reason.as_str(),
                        usage.input,
                        usage.cache_read,
                        usage.cache_write,
                        usage.output,
                        usage.cost.total
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                Event::Error { message, .. } => {
                    let _ = writeln!(stdout);
                    return Err(message
                        .error_message
                        .unwrap_or_else(|| "the model returned an error".into()));
                }
                _ => {}
            }
        }
        Err("the stream ended without a result".into())
    })
}
