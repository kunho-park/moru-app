use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use moru_agent::ModelClient;
use moru_llm::catalog::Thinking;
use moru_llm::retry;
use moru_llm::{Client, Effort, Event, Message, Model, Protocol, Request, UserContent};
use moru_web_client::CancellationToken;
use serde_json::json;
use url::{Host, Url};

use super::{CANCELLED, Emit, Fields, ToolStream, check_cancel, json_line};
use crate::models::{
    ApprovedClient, CHATGPT_PROVIDER, LOCALS, PUBLIC, rated, valid_key, valid_model_id,
};
use crate::{Environment, Workbench};

const MAX_PROMPT_BYTES: usize = 32 * 1024;
const DEFAULT_OUTPUT_TOKENS: u64 = 2048;
const MAX_OUTPUT_TOKENS: u64 = 128_000;

pub(super) async fn run(
    wb: &Workbench,
    fields: Fields<'_>,
    stdin: Option<String>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let provider = fields.required("provider")?;
    let name = fields.required("model")?;
    if !valid_model_id(name) {
        return Err("올바른 모델 이름을 입력해요.".into());
    }
    let id = format!("{provider}/{name}");
    let prompt = fields.required("prompt")?;
    let system = fields.text("system").filter(|text| !text.trim().is_empty());
    if prompt.len() + system.map_or(0, str::len) > MAX_PROMPT_BYTES {
        return Err("메시지와 시스템 프롬프트를 합쳐 32 KiB 이하로 입력해요.".into());
    }
    let reasoning: Option<Effort> = fields.text("reasoning").map(str::parse).transpose()?;
    let requested_tokens = fields.number("max_tokens")?;
    let alternate = fields.text("base_url");
    if provider == CHATGPT_PROVIDER {
        if alternate.is_some() {
            return Err("ChatGPT 요금제는 OpenAI의 공식 로그인·모델 주소에만 연결돼요.".into());
        }
        if reasoning.is_some() || requested_tokens.is_some() {
            return Err("ChatGPT 요금제 연결에서는 추론 강도와 최대 토큰 수를 지정할 수 없어요. 이 옵션은 API 모델이나 로컬 모델에서 사용해요.".into());
        }
    }

    let (model, max_tokens) = if let Some(address) = alternate {
        let url = endpoint(address)?;
        if let Environment::Portable { model_origin, .. } = &wb.0.environment
            && (!model_origin
                .as_ref()
                .is_some_and(|origin| origin.origin() == url.origin())
                || stdin.is_some())
        {
            return Err("미리보기 도구는 설정된 로컬 서버에 키 없이 연결해요.".into());
        }
        let mut facts = alternate_model(wb, provider, name, &url, reasoning)?;
        let max_tokens = output_tokens(&facts, requested_tokens)?;
        let limit = output_limit_note(max_tokens);
        let key = stdin
            .map(|mut key| {
                key.truncate(key.trim_end().len());
                if !valid_key(&key) {
                    return Err(
                        "이 서버 전용 API 키를 입력해요. 계정 토큰은 사용할 수 없어요.".to_owned(),
                    );
                }
                Ok(key)
            })
            .transpose()?;
        let auth = if key.is_some() {
            "이 서버 전용으로 입력한 키를 이번 요청에만 사용해요."
        } else {
            "API 키 없이 연결해요."
        };
        wb.approve(
            "별도 모델 서버에 연결",
            format!(
                "{id}\n{url}\n메시지와 시스템 프롬프트만 한 번 보내요.{limit}\n{auth}\n저장된 API 키나 요금제 로그인은 보내지 않아요. 서버에서 요금을 청구할 수 있어요."
            ),
        ).await?;
        check_cancel(cancel)?;
        let http = tokio::select! {
            biased;
            _ = cancel.cancelled() => return cancelled(emit),
            result = alternate_transport(wb, &url) => result?,
        };
        facts
            .base_url
            .truncate(facts.base_url.trim_end_matches('/').len());
        let redact = key.as_deref().map(Arc::<str>::from);
        let client = Client::with_http_client(facts, key, http);
        (
            ApprovedClient::Http {
                client: Box::new(client),
                redact,
            },
            max_tokens,
        )
    } else {
        if stdin.is_some() {
            return Err("별도 서버 주소를 사용할 때만 일회용 키를 입력해요. 기본 연결은 설정의 계정을 사용해요.".into());
        }
        let facts = wb.resolve_model(&id)?;
        validate_effort(&facts, reasoning)?;
        let max_tokens = if provider == CHATGPT_PROVIDER {
            None
        } else {
            output_tokens(&facts, requested_tokens)?
        };
        let limit = output_limit_note(max_tokens);
        let billing = if provider == CHATGPT_PROVIDER {
            "연결된 ChatGPT 요금제의 사용량이나 크레딧을 사용해요. OpenAI API 결제로 전환하지 않아요.".to_owned()
        } else if LOCALS.contains(&provider) {
            "내 컴퓨터의 모델 서버로 보내요. 서버가 외부 API를 쓰면 요금이 생길 수 있어요."
                .to_owned()
        } else {
            let rates = facts.cost.rates;
            let unit = if rated(&facts) {
                format!(
                    " · 100만 토큰당 입력 ${}, 출력 ${}",
                    rates.input, rates.output
                )
            } else {
                String::new()
            };
            format!(
                "저장한 {provider} API 키로 요청해요. 공급자가 API 사용량을 청구할 수 있어요{unit}."
            )
        };
        wb.approve(
            "모델에 한 번 보내기",
            format!("{id}\n메시지와 시스템 프롬프트만 한 번 보내요.{limit}\n{billing}"),
        )
        .await?;
        check_cancel(cancel)?;
        let model = tokio::select! {
            biased;
            _ = cancel.cancelled() => return cancelled(emit),
            result = wb.load_model(&id) => result?,
        };
        (model, max_tokens)
    };

    let request = Request {
        system: system.into_iter().map(str::to_owned).collect(),
        messages: vec![Message::User(UserContent::from(prompt))],
        reasoning,
        max_tokens,
        ..Request::default()
    };
    check_cancel(cancel)?;
    stream(&model, &id, &request, cancel, emit).await
}

fn output_tokens(model: &Model, requested: Option<u64>) -> Result<Option<u64>, String> {
    if model.omit_max_output_tokens {
        if requested.is_some() {
            return Err("이 모델은 최대 출력 토큰을 지정할 수 없어요.".into());
        }
        return Ok(None);
    }
    let max = model
        .max_tokens
        .unwrap_or(MAX_OUTPUT_TOKENS)
        .min(MAX_OUTPUT_TOKENS);
    let tokens = requested.unwrap_or(DEFAULT_OUTPUT_TOKENS.min(max));
    if (1..=max).contains(&tokens) {
        Ok(Some(tokens))
    } else {
        Err(format!("최대 출력 토큰을 1~{max} 사이로 입력해요."))
    }
}

fn output_limit_note(limit: Option<u64>) -> String {
    limit.map_or_else(String::new, |n| format!(" 최대 출력 {n}토큰을 요청해요."))
}

fn validate_effort(model: &Model, effort: Option<Effort>) -> Result<(), String> {
    if effort.is_some() && model.protocol != Protocol::OllamaChat && !model.reasoning {
        return Err(
            "이 모델에는 확인된 추론 강도 설정이 없어요. 이 옵션을 비우거나 지원 모델을 선택해요."
                .into(),
        );
    }
    Ok(())
}

fn alternate_model(
    wb: &Workbench,
    provider: &str,
    name: &str,
    url: &Url,
    reasoning: Option<Effort>,
) -> Result<Model, String> {
    let mut model = if provider == "custom" || LOCALS.contains(&provider) {
        let protocol = if provider == "ollama" {
            Protocol::OllamaChat
        } else {
            Protocol::OpenAiCompletions
        };
        let mut model = Model::unlisted(provider, name, protocol, url.as_str());
        // An explicitly selected scale on an otherwise unlisted compatible
        // server is sent as-is; unsupported models will return their own error.
        if let Some(effort) = reasoning {
            model.reasoning = true;
            model.thinking = Some(Thinking {
                efforts: vec![effort],
                ..Default::default()
            });
        }
        model
    } else if PUBLIC.contains(&provider) {
        let mut model = wb.resolve_model(&format!("{provider}/{name}"))?;
        validate_effort(&model, reasoning)?;
        model.base_url = url.as_str().to_owned();
        model
    } else {
        return Err("별도 서버에는 지원되는 API·로컬 제공자 또는 custom을 선택해요.".into());
    };
    // The alternate endpoint owns its price and identity, even when the wire
    // protocol comes from a known provider. Never carry catalog headers over.
    model.cost = Default::default();
    model.headers.clear();
    Ok(model)
}

fn endpoint(input: &str) -> Result<Url, String> {
    let invalid = || {
        "서버 주소는 로컬 HTTP 또는 공개 HTTPS 주소여야 해요. 사용자 정보, 쿼리, 조각은 넣을 수 없어요.".to_owned()
    };
    if input.len() > 2048
        || !input
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\\%@?#".contains(&b))
    {
        return Err(invalid());
    }
    let (scheme, rest) = input.split_once("://").ok_or_else(invalid)?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if path.split('/').any(|part| matches!(part, "." | "..")) || path.contains("//") {
        return Err(invalid());
    }
    let url = Url::parse(input).map_err(|_| invalid())?;
    if authority.is_empty() || url.port_or_known_default().is_none_or(|port| port == 0) {
        return Err(invalid());
    }
    match (scheme, url.host()) {
        ("http", Some(Host::Ipv4(ip)))
            if ip == std::net::Ipv4Addr::LOCALHOST
                && authority.split(':').next() == Some("127.0.0.1") =>
        {
            Ok(url)
        }
        ("http", Some(Host::Ipv6(ip)))
            if ip.is_loopback() && (authority == "[::1]" || authority.starts_with("[::1]:")) =>
        {
            Ok(url)
        }
        ("https", Some(Host::Domain(host))) if public_host(host) => Ok(url),
        _ => Err(invalid()),
    }
}

fn public_host(host: &str) -> bool {
    host.contains('.')
        && host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && ![
            "localhost",
            "local",
            "internal",
            "onion",
            "home",
            "lan",
            "test",
            "invalid",
        ]
        .contains(&host.rsplit('.').next().unwrap_or_default())
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_loopback()
                && !ip.is_documentation()
                && !matches!(
                    (a, b, c),
                    (0 | 224..=255, _, _) | (100, 64..=127, _) | (192, 0, 0) | (198, 18..=19, _)
                )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (a & 0xe000) == 0x2000 && !matches!((a, b), (0x2001, 0 | 0xdb8) | (0x2002 | 0x3fff, _))
        }
    }
}

async fn alternate_transport(wb: &Workbench, url: &Url) -> Result<reqwest::Client, String> {
    let Some(host) = url.domain() else {
        return Ok(wb.0.model_transport.clone());
    };
    let port = url
        .port_or_known_default()
        .ok_or("서버 포트를 확인할 수 없어요.")?;
    let addrs: Vec<_> = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| "서버 주소를 확인하는 시간이 지났어요.")?
    .map_err(|_| "서버 주소를 확인할 수 없어요.")?
    .collect();
    if addrs.is_empty() || !addrs.iter().all(|address| public_ip(address.ip())) {
        return Err("HTTPS 서버가 공개 네트워크 주소로 연결되지 않아요.".into());
    }
    reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        // Bind the validated addresses to this client so a second lookup
        // cannot move the approved request to a private interface.
        .resolve_to_addrs(host, &addrs)
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(150))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| "모델 서버 연결을 준비할 수 없어요.".into())
}

fn cancelled(emit: Emit<'_>) -> Result<i32, String> {
    emit(
        ToolStream::Stderr,
        "응답을 중단했어요. 공급자가 이미 시작된 호출의 사용량을 계산할 수 있어요.\n",
    );
    Ok(CANCELLED)
}

async fn stream(
    model: &ApprovedClient,
    id: &str,
    request: &Request,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let (mut events, key) = match model {
        ApprovedClient::Http { client, redact } => {
            // Stream the raw deltas through a cross-frame redactor. The
            // workbench's general wrapper only redacts a complete match.
            (
                Box::pin(client.stream(request)) as moru_agent::model::EventBoxStream,
                redact.as_deref(),
            )
        }
        ApprovedClient::ChatGpt(_) => (model.stream(request), None),
    };
    let mut text = Redaction::new(key);
    let mut thought = Redaction::new(key);
    let stdout = |s: &str| emit(ToolStream::Stdout, s);
    let stderr = |s: &str| emit(ToolStream::Stderr, s);
    loop {
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled() => return cancelled(emit),
            event = events.next() => event,
        };
        match event {
            Some(Event::TextDelta { delta, .. }) => text.push(&delta, &stdout),
            Some(Event::ThinkingDelta { delta, .. }) => thought.push(&delta, &stderr),
            Some(Event::ThinkingEnd { .. }) => stderr("\n"),
            Some(Event::ToolCallEnd { .. }) => {
                stderr("모델이 도구 호출을 요청했지만 실행하지 않았어요.\n")
            }
            Some(Event::Done { reason, message }) => {
                text.finish(&stdout);
                thought.finish(&stderr);
                stdout("\n");
                let u = message.usage;
                json_line(
                    emit,
                    ToolStream::Stderr,
                    &json!({
                        "event":"usage", "model":id, "reason":reason.as_str(),
                        "input":u.input, "output":u.output, "cache_read":u.cache_read,
                        "cache_write":u.cache_write, "total_tokens":u.total_tokens,
                        "reasoning_tokens":u.reasoning_tokens,
                        "cost_usd":rated(model.facts()).then_some(u.cost.total),
                    }),
                )?;
                return Ok(0);
            }
            Some(Event::Error { reason, message }) => {
                text.finish(&stdout);
                thought.finish(&stderr);
                stdout("\n");
                let raw = message
                    .error_message
                    .as_deref()
                    .unwrap_or("모델 응답에 문제가 생겼어요.");
                let safe =
                    key.map_or_else(|| raw.into(), |secret| raw.replace(secret, "<redacted>"));
                let detail: String = safe
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .take(2048)
                    .collect();
                json_line(
                    emit,
                    ToolStream::Stderr,
                    &json!({
                        "event":"error", "model":id, "reason":reason.as_str(),
                        "status":message.error_status, "classification":message.error_id.map(retry::describe),
                        "retry_after_ms":retry::extract_retry_hint(None, Some(&safe), None), "message":detail,
                    }),
                )?;
                return Ok(1);
            }
            None => return Err("모델이 결과 없이 연결을 닫았어요.".into()),
            _ => {}
        }
    }
}

struct Redaction<'a> {
    key: Option<&'a str>,
    prefix: String,
}

impl<'a> Redaction<'a> {
    fn new(key: Option<&'a str>) -> Self {
        Self {
            key,
            prefix: String::new(),
        }
    }

    fn push(&mut self, delta: &str, emit: &impl Fn(&str)) {
        let Some(key) = self.key else {
            emit(delta);
            return;
        };
        let joined;
        let mut text = if self.prefix.is_empty() {
            delta
        } else {
            self.prefix.push_str(delta);
            joined = std::mem::take(&mut self.prefix);
            &joined
        };
        while let Some(i) = text.find(key) {
            emit(&text[..i]);
            emit("<redacted>");
            text = &text[i + key.len()..];
        }
        let bytes = text.as_bytes();
        let k = key.as_bytes();
        let partial = (1..=bytes.len().min(k.len() - 1))
            .rev()
            .find(|&len| bytes.ends_with(&k[..len]))
            .unwrap_or(0);
        let (ready, pending) = text.split_at(text.len() - partial);
        if !ready.is_empty() {
            emit(ready);
        }
        self.prefix.push_str(pending);
    }

    fn finish(&self, emit: &impl Fn(&str)) {
        if !self.prefix.is_empty() {
            emit(&self.prefix);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn admits_only_explicit_http_loopback_or_public_https_syntax() {
        for valid in [
            "http://127.0.0.1:1234/v1",
            "http://[::1]:11434",
            "https://gateway.example.com:443/api/v1",
        ] {
            assert!(endpoint(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "http://localhost:8080",
            "http://127.1:8080",
            "http://0x7f000001:8080",
            "http://10.0.0.2/v1",
            "https://192.168.1.10/",
            "https://localhost/",
            "https://host.local/",
            "https://a@demo.example.com",
            "https://demo.example.com/v1?key=placeholder",
            "https://demo.example.com/a/../v1",
            "https://demo.example.com/v1#fragment",
        ] {
            assert!(endpoint(invalid).is_err(), "{invalid}");
        }
        assert!(public_ip("93.184.216.34".parse().unwrap()));
        for private in [
            "127.0.0.1",
            "::1",
            "100.64.0.1",
            "169.254.169.254",
            "::ffff:10.0.0.1",
            "fc00::1",
        ] {
            assert!(!public_ip(private.parse().unwrap()), "{private}");
        }
    }

    #[test]
    fn redacts_echoed_test_marker_across_adjacent_utf8_chunks() {
        let output = RefCell::new(String::new());
        let emit = |text: &str| output.borrow_mut().push_str(text);
        let mut scrub = Redaction::new(Some("fixture-marker"));
        for delta in ["봄 fi", "xture-mar", "ker 둘 ", "fixture-marker", " f"] {
            scrub.push(delta, &emit);
        }
        scrub.finish(&emit);
        assert_eq!(output.into_inner(), "봄 <redacted> 둘 <redacted> f");
    }
}
