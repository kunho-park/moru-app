use moru_web_client::CancellationToken;
use serde::Serialize;
use serde_json::json;
use tokio::sync::mpsc;
use url::Url;
use uuid::Uuid;

use super::{CANCELLED, Emit, Fields, ToolStream, check_cancel, json_line};
use crate::claude_code::{self, ClaudeState};
use crate::codex::CodexState;
use crate::models::plan::{CODEX_PROVIDER, is_plan_provider};
use crate::models::{CHATGPT_PROVIDER, LOCALS, PUBLIC, valid_key};
use crate::signin::Problem;
use crate::{ChatGptAccount, ClaudeAccount, CodexStep, Workbench};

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
    if provider == claude_code::PROVIDER {
        if fields.flag("api_key") || device || manual || stdin.is_some() {
            return Err(
                "Claude Code는 브라우저에서만 로그인해요. API 키를 쓰려면 anthropic을 선택해요."
                    .into(),
            );
        }
        let (_send, prompts) = mpsc::unbounded_channel();
        let login = wb.0.claude.login(None, |_| {});
        let Some(account) = wait(login, prompts, cancel, emit).await? else {
            emit(ToolStream::Stderr, "Claude Code 로그인을 중단했어요.\n");
            return Ok(CANCELLED);
        };
        let connected = account.state == ClaudeState::Ready;
        emit_claude(emit, &account)?;
        return Ok(if connected { 0 } else { 1 });
    }
    if is_plan_provider(provider) {
        if fields.flag("api_key") || stdin.is_some() {
            return Err("ChatGPT 요금제 연결에는 API 키를 쓰지 않아요. OpenAI API 결제를 쓰려면 openai를 선택해요.".into());
        }
        if device && provider == CHATGPT_PROVIDER {
            return Err("공식 ChatGPT 데스크톱 로그인은 기기 코드를 지원하지 않아요. 기기 코드를 쓰려면 openai-codex를 선택해요.".into());
        }
        if wb.0.environment.portable() {
            return Err("미리보기 도구에서는 ChatGPT 요금제를 연결할 수 없어요.".into());
        }
        check_cancel(cancel)?;
        let connected = if provider == CODEX_PROVIDER {
            codex_login(wb, device, manual, cancel, emit)
                .await?
                .map(|state| state == CodexState::Connected)
        } else {
            chatgpt_login(wb, manual, cancel, emit)
                .await?
                .map(|account| account == ChatGptAccount::Connected)
        };
        let Some(connected) = connected else {
            emit(ToolStream::Stderr, "ChatGPT 로그인을 중단했어요.\n");
            return Ok(CANCELLED);
        };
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

async fn chatgpt_login(
    wb: &Workbench,
    manual: bool,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<Option<ChatGptAccount>, String> {
    let (send, prompts) = mpsc::unbounded_channel();
    let chatgpt = &wb.0.chatgpt;
    let account = if manual {
        let login = chatgpt.login_manual(move |url| copied(url, &send), None, false);
        wait(login, prompts, cancel, emit).await?
    } else {
        let login = chatgpt.login(wb.0.shell.clone(), Uuid::new_v4(), None, false);
        wait(login, prompts, cancel, emit).await?
    };
    if let Some(account) = account {
        emit_plan(emit, CHATGPT_PROVIDER, account)?;
    }
    Ok(account)
}

async fn codex_login(
    wb: &Workbench,
    device: bool,
    manual: bool,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<Option<CodexState>, String> {
    let (send, prompts) = mpsc::unbounded_channel();
    let shell = wb.0.shell.clone();
    let links = send.clone();
    let login = wb.0.codex.login(
        move |url| {
            if manual {
                copied(url, &links)
            } else {
                shell.open_browser(&url)
            }
        },
        None,
        device,
        move |step| {
            if let CodexStep::Device { url, code } = step {
                let _ = send.send(Prompt::Code { url, code });
            }
        },
    );
    let state = wait(login, prompts, cancel, emit)
        .await?
        .map(|account| account.state());
    if let Some(state) = state {
        emit_plan(emit, CODEX_PROVIDER, state)?;
    }
    Ok(state)
}

/// What a sign-in asks of the person.
enum Prompt {
    /// Open this in a browser on this computer.
    Link(Url),
    /// Enter `code` at `url`, in any browser.
    Code { url: String, code: String },
}

/// Hands the sign-in page over as a link instead of opening it.
fn copied(url: Url, prompts: &mpsc::UnboundedSender<Prompt>) -> Result<(), String> {
    if !official_link(&url) {
        return Err("OpenAI 공식 로그인 주소를 확인하지 못했어요.".into());
    }
    prompts
        .send(Prompt::Link(url))
        .map_err(|_| "로그인 창을 닫았어요.".into())
}

/// `login`'s account, with what it asks written out on the way; `None` once
/// the person stops it.
async fn wait<T>(
    login: impl Future<Output = Result<T, Problem>>,
    mut prompts: mpsc::UnboundedReceiver<Prompt>,
    cancel: &CancellationToken,
    emit: Emit<'_>,
) -> Result<Option<T>, String> {
    tokio::pin!(login);
    loop {
        // The runner marks this entire procedure's output transient.
        let (how, what) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(None),
            Some(prompt) = prompts.recv() => match prompt {
                Prompt::Link(url) => (
                    "아래 주소를 같은 컴퓨터의 브라우저에서 열어요. 앱이 로그인 결과를 기다리고 있어요.\n",
                    format!("{url}\n"),
                ),
                Prompt::Code { url, code } => (
                    "아래 주소를 브라우저에서 열고 코드를 입력해요. 앱이 로그인 결과를 기다리고 있어요.\n",
                    format!("{url}\n{code}\n"),
                ),
            },
            result = &mut login => return Ok(Some(result?)),
        };
        emit(ToolStream::Stderr, how);
        emit(ToolStream::Stdout, &what);
    }
}

fn official_link(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("auth.openai.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "/api/accounts/authorize" | "/oauth/authorize")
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
    let accounts = [
        CHATGPT_PROVIDER,
        CODEX_PROVIDER,
        claude_code::PROVIDER,
        "custom",
    ];
    for &provider in accounts.iter().chain(PUBLIC).chain(LOCALS) {
        check_cancel(cancel)?;
        ok &= status_of(wb, provider, emit).await?;
    }
    Ok(if ok { 0 } else { 1 })
}

async fn status_of(wb: &Workbench, provider: &str, emit: Emit<'_>) -> Result<bool, String> {
    if is_plan_provider(provider) {
        let shown = if provider == CODEX_PROVIDER {
            match wb.0.codex.account().await {
                Ok(account) => emit_plan(emit, provider, account.state()).map(|()| None)?,
                Err(problem) => Some(problem),
            }
        } else {
            match wb.0.chatgpt.account().await {
                Ok(account) => emit_plan(emit, provider, account).map(|()| None)?,
                Err(problem) => Some(problem),
            }
        };
        if let Some(problem) = shown {
            json_line(
                emit,
                ToolStream::Stderr,
                &json!({"provider":provider,"status":"unavailable","error":problem.text}),
            )?;
            return Ok(false);
        }
    } else if provider == claude_code::PROVIDER {
        emit_claude(emit, &wb.0.claude.account().await)?;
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
    if is_plan_provider(provider) {
        if wb.0.environment.portable() {
            return Err("미리보기 도구에는 저장된 ChatGPT 연결이 없어요.".into());
        }
        check_cancel(cancel)?;
        if provider == CODEX_PROVIDER {
            let account = wb.0.codex.logout().await?;
            emit_plan(emit, provider, account.state())?;
        } else {
            let account = wb.0.chatgpt.logout().await?;
            emit_plan(emit, provider, account)?;
        }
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

fn emit_plan(emit: Emit<'_>, provider: &str, status: impl Serialize) -> Result<(), String> {
    json_line(
        emit,
        ToolStream::Stdout,
        &json!({"provider":provider,"mode":"chatgpt_plan","status":status}),
    )
}

fn emit_claude(emit: Emit<'_>, account: &ClaudeAccount) -> Result<(), String> {
    let status = json!({
        "provider": claude_code::PROVIDER,
        "mode": "claude_code",
        "status": account.state,
        "pays": account.pays,
        "organization": account.organization,
    });
    json_line(emit, ToolStream::Stdout, &status)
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
            "Claude 구독은 이 컴퓨터의 Claude Code로 연결해요. claude-code를 선택해요."
        }
        claude_code::PROVIDER => {
            "Claude Code의 로그인은 Claude Code가 관리해요. 로그아웃하려면 터미널에서 claude auth logout을 실행해요."
        }
        "codex" => {
            "다른 앱의 ChatGPT 로그인을 가져오지 않아요. openai-codex를 선택해 모루에서 로그인해요."
        }
        "custom" => {
            "별도 서버의 키는 저장하지 않아요. 모델 대화에서 base_url과 그 서버 전용 키를 한 번 입력해요."
        }
        _ if LOCALS.contains(&provider) => "로컬 모델 서버에는 저장할 로그인 정보가 없어요.",
        _ => {
            "이 제공자의 CLI·구독 로그인을 가져오지 않아요. 지원되는 API·로컬 제공자나 chatgpt, openai-codex를 선택해요."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_link_is_only_first_party_and_has_no_private_hint() {
        let base = "https://auth.openai.com/api/accounts/authorize";
        for page in [base, "https://auth.openai.com/oauth/authorize"] {
            assert!(official_link(
                &Url::parse(&format!("{page}?response_type=code&state=fixture")).unwrap()
            ));
        }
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
