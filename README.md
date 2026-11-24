<div align="center">

<img src="desktop/build/icon.png" width="80" alt="">

# moru

마인크래프트 모드팩 한글패치를 만드는 데스크톱 앱

[![Release](https://img.shields.io/github/v/release/kunho-park/moru-app)](https://github.com/kunho-park/moru-app/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/kunho-park/moru-app/total)](https://github.com/kunho-park/moru-app/releases)
[![License](https://img.shields.io/github/license/kunho-park/moru-app)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-moru-5865F2?logo=discord&logoColor=white)](https://discord.gg/UBkvjNgvYX)

**[다운로드](https://github.com/kunho-park/moru-app/releases/latest)** · [moru.gg](https://moru.gg) · [디스코드](https://discord.gg/UBkvjNgvYX)

</div>

<br>

![모드팩 스캔 화면](docs/images/scan.png)

모드팩 폴더를 고르면 번역할 텍스트를 찾아 AI로 번역하고, 게임에 바로 넣을 수 있는 리소스팩으로 묶어 줘요.
만든 한글패치는 [moru.gg](https://moru.gg)에 올려서 다른 사람도 받을 수 있어요.

## 설치

[Releases](https://github.com/kunho-park/moru-app/releases/latest)에서 받으면 돼요. Windows는 `.exe`, macOS는 Apple Silicon용 `.dmg`가 있어요.

macOS 빌드는 Apple 개발자 서명이 없어서 처음 열 때 막힐 수 있어요. 시스템 설정 → 개인정보 보호 및 보안에서 '그래도 열기'를 누르면 되고,
자동 업데이트가 안 되니 새 버전은 직접 받아 주세요.

번역하려면 AI 모델이 하나 있어야 해요.

- API 키: OpenAI, Anthropic, Google Gemini, DeepSeek, xAI, OpenRouter
- 구독 로그인: Claude Code, Codex, Gemini CLI(Antigravity). 이 컴퓨터에 로그인돼 있으면 키 없이 그대로 써요.
- 로컬: Ollama, 또는 LM Studio나 vLLM 같은 OpenAI 호환 서버

모델 없이 손으로 번역할 수도 있어요.

## 번역하는 것

- 모드 jar 안의 언어 파일
- FTB Quests, BetterQuesting, Heracles, Vault Hunters 퀘스트
- Patchouli, Tinkers' Construct 가이드북
- KubeJS 언어 파일과 스크립트에 적힌 아이템 이름
- Origins 종족 설명, Puffish Skills 스킬 트리

모드가 문구를 자바 코드에 직접 넣어 둔 경우는 언어 파일로는 바꿀 수가 없어요. 이런 문구는 번역하지 않고 목록으로 따로 보여 줘요.

## 기능

- `%s`, `§a`, `$(item)` 같은 서식 코드는 번역 전에 빼 두었다가 그대로 돌려놓아요.
- 용어사전과 번역 메모리를 써요. moru.gg에 모인 커뮤니티 용어도 받아 와요.
- 모드팩이 업데이트되면 예전 번역에서 원문이 그대로인 줄은 다시 쓰고, 바뀐 줄만 새로 번역해요.
- 중간에 멈춰도 끝난 부분은 남아 있어서 이어서 번역하면 돼요. 여러 모드팩을 대기열에 넣어 두고 차례로 돌릴 수도 있어요.
- 검수 화면에서 실패나 경고가 난 줄부터 보고, 직접 고치거나 다시 번역해요.
- 결과물은 리소스팩과 덮어쓰기 파일(KubeJS, FTB Quests, config) 두 개예요. 덮어쓰기 파일은 필요한 모드팩에서만 나와요.
  아이템 이름 옆에 영어 원문을 같이 적은 리소스팩도 만들 수 있어요.
- 일본어, 중국어(간체 · 번체)로도 번역할 수 있어요.
- 다 끝나면 앱에서 바로 moru.gg에 올려요. 로그인 안 해도 올릴 수 있고, 디스코드로 로그인하면 내 이름으로 올라가요.

## 소스에서 실행

엔진은 Python 3.13과 [uv](https://docs.astral.sh/uv/), 앱은 Electron + React와 [bun](https://bun.sh)을 써요.

```bash
cd engine
uv sync
uv run pytest
uv run python -m moru_engine.cli scan ./test/modpack

cd ../desktop
bun install
bun run dev        # 엔진도 같이 떠요
```

```
engine/      번역 엔진, 앱이 붙는 로컬 서버(FastAPI)
desktop/     Electron 앱
contracts/   API 명세. engine-api.yaml(앱 ↔ 엔진), web-api.yaml(앱 ↔ moru.gg)
crates/      다음 버전 Rust 코드
app/         다음 버전 화면(Svelte)
design/      색, 글꼴 토큰. moru.gg와 같이 써요
golden/      지금 엔진의 출력. Rust 코드를 이걸로 테스트해요
```

## 다음 버전

앱을 Rust로 다시 만들고 있어요. 채팅으로 "이 모드팩 번역해 줘"라고 하면 스캔부터 번역, 검수, 업로드까지 알아서 하는 앱이 목표예요.
지금 엔진을 모듈 단위로 옮기는 중이고, 옮긴 모듈은 `golden/`에 저장해 둔 지금 엔진의 결과와 바이트 단위로 같아야 해요.

```bash
cargo test
cargo run -p moru-cli -- golden check              # golden/ 전부 다시 계산해서 비교
(cd engine && uv run python tools/golden_dump.py)   # 엔진 동작을 바꿨다면 golden/ 다시 만들기
(cd app && bun install && bun run dev)              # 화면만 브라우저로
```

## 버그 제보

[Issues](https://github.com/kunho-park/moru-app/issues)나 [디스코드](https://discord.gg/UBkvjNgvYX)에 남겨 주세요. 오류 화면에 나온 원문 메시지랑
모드팩 이름, 버전을 같이 적어 주면 찾기가 훨씬 쉬워요.

PR 전에는 `uv run pytest`, `bun run typecheck`, `cargo test`를 한 번씩 돌려 주세요.

## 릴리스

```bash
scripts/bump-version.sh 1.5.0 --tag   # desktop, engine 버전 맞추고 커밋 + 태그
git push origin main v1.5.0
```

태그를 push하면 GitHub Actions가 Windows, macOS 설치 파일을 만들어 Release 초안에 올려요. 초안을 게시해야 앱 자동 업데이트에 잡혀요.

## English

moru is a desktop app that translates Minecraft modpacks with AI, mainly into Korean (Japanese and Chinese work too), and shares the
result on [moru.gg](https://moru.gg). Grab the installer from [Releases](https://github.com/kunho-park/moru-app/releases/latest).

## 라이선스

[MIT](LICENSE)
