use moru_web_client::CancellationToken;
use serde_json::json;
use tokio::sync::oneshot;
use url::Url;

use super::{CANCELLED, Emit, Fields, ToolStream, check_cancel, json_line};
use crate::models::{CHATGPT_PROVIDER, LOCALS, PUBLIC, valid_key};
use crate::{ChatGptAccount, Workbench};

pub(super) async fn login(
    wb: &Workbench,
    fields: Fields<'_>,
    stdin: Option<String>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let provider = fields.required("provider")?;
    let device = fields.flag("device");
    let manual = fields.flag("no_browser");
    if provider == CHATGPT_PROVIDER {
        if fields.flag("api_key") || stdin.is_some() {
            return Err("ChatGPT 요금제 연결에는 API 키를 쓰지 않아요. OpenAI API 결제를 쓰려면 openai를 선택해요.".into());
        }
        if device {
            return Err("공식 ChatGPT 데스크톱 로그인은 기기 코드나 무인 로그인을 지원하지 않아요. 같은 컴퓨터에서 브라우저로 로그인하거나 로그인 주소를 복사해 열어요.".into());
        }
        if wb.0.environment.portable() {
            return Err("미리보기 도구에서는 ChatGPT 요금제를 연결할 수 없어요.".into());
        }
        wb.approve(
            "ChatGPT 요금제 연결",
            if manual {
                "OpenAI 공식 로그인 주소를 복사해 같은 컴퓨터에서 열어요. 이 주소는 저장되지 않아요.".into()
            } else {
                "브라우저에서 OpenAI 공식 로그인 페이지를 열어요.".into()
            },
        ).await?;
        check_cancel(cancel)?;
        let result = if manual {
            manual_login(wb, cancel, emit).await?
        } else {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                result = wb.chatgpt_login(uuid::Uuid::new_v4(), None, None) => Some(result?),
            }
        };
        let Some(account) = result else {
            emit(ToolStream::Stderr, "ChatGPT 로그인을 중단했어요.\n");
            return Ok(CANCELLED);
        };
        let connected = matches!(&account, ChatGptAccount::Connected);
        emit_plan(emit, account)?;
        return Ok(if connected { 0 } else { 1 });
    }

    if !PUBLIC.contains(&provider) {
        return Err(unavailable(provider).into());
    }
    if device || manual {
        return Err("이 제공자는 모루에서 API 키로만 연결해요. 기기 코드와 브라우저 옵션을 끄고 이 제공자의 API 키를 입력해요.".into());
    }
    let key = stdin.ok_or("이 제공자의 API 키를 입력해요.")?;
    if !valid_key(key.trim()) {
        return Err("이 제공자의 API 키를 입력해요. 계정 토큰은 사용할 수 없어요.".into());
    }
    check_cancel(cancel)?;
    // This records the key in the workbench's keychain, not the CLI's. It
    // does not claim that the provider accepted a call with the key.
    wb.set_provider_key(provider.to_owned(), key).await?;
    emit_key(emit, provider, "key_saved")?;
    Ok(0)
}

async fn manual_login(
    wb: &Workbench,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<Option<ChatGptAccount>, String> {
    let (send, mut link) = oneshot::channel();
    let login = wb.0.chatgpt.login_manual(
        move |url| {
            if !official_link(&url) {
                return Err("OpenAI 공식 로그인 주소를 확인하지 못했어요.".into());
            }
            send.send(url).map_err(|_| "로그인 창을 닫았어요.".into())
        },
        None,
        false,
    );
    tokio::pin!(login);
    let mut waiting = true;
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(None),
            result = &mut link, if waiting => {
                waiting = false;
                if let Ok(url) = result {
                    emit(ToolStream::Stderr, "아래 주소를 같은 컴퓨터의 브라우저에서 열어요. 앱이 로그인 결과를 기다리고 있어요.\n");
                    // The runner marks this entire procedure's output transient.
                    emit(ToolStream::Stdout, url.as_str());
                    emit(ToolStream::Stdout, "\n");
                }
            }
            result = &mut login => return result.map(Some),
        }
    }
}

fn official_link(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("auth.openai.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/api/accounts/authorize"
        && url.fragment().is_none()
        && url.query_pairs().all(|(key, _)| {
            !matches!(
                &*key,
                "id_token_hint" | "login_hint" | "access_token" | "refresh_token" | "code"
            )
        })
}

pub(super) async fn status(
    wb: &Workbench,
    fields: Fields<'_>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    if let Some(provider) = fields
        .text("provider")
        .filter(|value| !value.trim().is_empty())
    {
        return Ok(if status_of(wb, provider, emit).await? {
            0
        } else {
            1
        });
    }
    let mut ok = true;
    for &provider in [CHATGPT_PROVIDER, "claude", "custom"]
        .iter()
        .chain(PUBLIC)
        .chain(LOCALS)
    {
        check_cancel(cancel)?;
        ok &= status_of(wb, provider, emit).await?;
    }
    Ok(if ok { 0 } else { 1 })
}

async fn status_of(wb: &Workbench, provider: &str, emit: Emit<'_>) -> Result<bool, String> {
    if provider == CHATGPT_PROVIDER {
        match wb.chatgpt_account().await {
            Ok(account) => emit_plan(emit, account)?,
            Err(error) => {
                json_line(
                    emit,
                    ToolStream::Stderr,
                    &json!({"provider":provider,"status":"unavailable","error":error}),
                )?;
                return Ok(false);
            }
        }
    } else if LOCALS.contains(&provider) {
        json_line(
            emit,
            ToolStream::Stdout,
            &json!({"provider":provider,"mode":"loopback","status":"no_credentials_required"}),
        )?;
    } else if PUBLIC.contains(&provider) {
        let status = if wb.0.environment.portable() {
            "unavailable"
        } else {
            match wb.provider_key_ready(provider).await {
                Ok(true) => "key_saved",
                Ok(false) => "no_key",
                Err(error) => {
                    json_line(
                        emit,
                        ToolStream::Stderr,
                        &json!({"provider":provider,"status":"keychain_unavailable","error":error}),
                    )?;
                    return Ok(false);
                }
            }
        };
        emit_key(emit, provider, status)?;
    } else {
        json_line(
            emit,
            ToolStream::Stdout,
            &json!({"provider":provider,"status":"unsupported","detail":unavailable(provider)}),
        )?;
    }
    Ok(true)
}

pub(super) async fn logout(
    wb: &Workbench,
    fields: Fields<'_>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<i32, String> {
    let provider = fields.required("provider")?;
    if provider == CHATGPT_PROVIDER {
        if wb.0.environment.portable() {
            return Err("미리보기 도구에는 저장된 ChatGPT 연결이 없어요.".into());
        }
        wb.approve(
            "ChatGPT 연결 해제",
            "모루에 연결된 ChatGPT 로그인을 해제해요.".into(),
        )
        .await?;
        check_cancel(cancel)?;
        let account = wb.chatgpt_logout().await?;
        emit_plan(emit, account)?;
    } else if PUBLIC.contains(&provider) {
        check_cancel(cancel)?;
        wb.set_provider_key(provider.to_owned(), String::new())
            .await?;
        emit_key(emit, provider, "no_key")?;
    } else {
        return Err(unavailable(provider).into());
    }
    Ok(0)
}

fn emit_plan(emit: Emit<'_>, account: ChatGptAccount) -> Result<(), String> {
    json_line(
        emit,
        ToolStream::Stdout,
        &json!({"provider":"chatgpt","mode":"chatgpt_plan","status":account}),
    )
}

fn emit_key(emit: Emit<'_>, provider: &str, status: &str) -> Result<(), String> {
    json_line(
        emit,
        ToolStream::Stdout,
        &json!({"provider":provider,"mode":"public_api_key","status":status}),
    )
}

fn unavailable(provider: &str) -> &'static str {
    match provider {
        "claude" | "claude-cli" | "anthropic-subscription" => {
            "Claude 구독은 공식 Claude 웹에서 사용해요. 모루에 연결해 번역하려면 anthropic과 별도의 Anthropic API 키를 사용해요."
        }
        "openai-codex" | "codex" => {
            "다른 앱의 ChatGPT 로그인을 가져오지 않아요. 공식 요금제 연결은 chatgpt를 선택해요."
        }
        "custom" => {
            "별도 서버의 키는 저장하지 않아요. 모델 대화에서 base_url과 그 서버 전용 키를 한 번 입력해요."
        }
        _ if LOCALS.contains(&provider) => "로컬 모델 서버에는 저장할 로그인 정보가 없어요.",
        _ => {
            "이 제공자의 CLI·구독 로그인을 가져오지 않아요. 지원되는 API·로컬 제공자 또는 chatgpt를 선택해요."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_link_is_only_first_party_and_has_no_private_hint() {
        let base = "https://auth.openai.com/api/accounts/authorize";
        assert!(official_link(
            &Url::parse(&format!("{base}?response_type=code&state=fixture")).unwrap()
        ));
        for value in [
            format!("{base}?id_token_hint=fixture"),
            format!("{base}?%63ode=fixture"),
            "https://auth.openai.com.invalid/api/accounts/authorize".into(),
            "http://auth.openai.com/api/accounts/authorize".into(),
        ] {
            assert!(!official_link(&Url::parse(&value).unwrap()), "{value}");
        }
    }
}
