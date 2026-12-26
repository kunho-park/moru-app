<div align="center">

<img src="docs/images/icon.png" width="128" alt="">

# moru

마인크래프트 모드팩과 맵을 원하는 언어로 번역해요.

[![Release](https://img.shields.io/github/v/release/kunho-park/moru-app?sort=semver)](https://github.com/kunho-park/moru-app/releases)
[![Downloads](https://img.shields.io/github/downloads/kunho-park/moru-app/total)](https://github.com/kunho-park/moru-app/releases)
[![License](https://img.shields.io/github/license/kunho-park/moru-app)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-moru-5865F2?logo=discord&logoColor=white)](https://discord.gg/UBkvjNgvYX)

**[다운로드](https://moru.gg/ko/download-app)** · [moru.gg](https://moru.gg) · [디스코드](https://discord.gg/UBkvjNgvYX) · [English](README.md)

</div>

<br>

![모드팩을 번역하는 화면. 얼마나 됐는지와 방금 고친 줄이 보여요](docs/images/work-ko.webp)

모드팩을 고르고 *번역 시작*을 누르면 내 언어로 플레이할 수 있어요. 모드 언어 파일, 퀘스트 북, 가이드북, 스크립트, 노획물과 구조물에서
글을 찾고, 이름 표기를 먼저 정하고, 번역한 다음 다른 모델이 원문과 맞대어 전부 읽고 고쳐서 게임에 넣어요.
[moru.gg](https://moru.gg)에 나누면 누구나 받을 수 있어요. Java 에디션 맵도 같은 방식이고, 번역된 월드 사본이 나와요.

어떤 언어든 어떤 언어로든 번역해요. 앱 화면은 한국어 · 영어 · 일본어 · 중국어예요.

## 이렇게 써요

1. **고르기.** CurseForge · Modrinth · Prism · MultiMC에 있는 모드팩이 앱을 열면 바로 보여요. 폴더, 모드팩 ZIP, 맵은 창 어디에나
   끌어다 놓아도 돼요.
2. **확인.** 같은 버전의 번역이 moru.gg에 이미 있으면 몇 초 만에 무료로 받아요. 이전 버전을 번역해 둔 모드팩이면 새 줄과 바뀐 줄만
   남아요.
3. **시작.** 몇 줄인지, 얼마나 걸리는지, 얼마가 드는지 한 화면에 나와요. 돈이 든다면 절대 넘지 않는 금액이, 구독이면 한도에서 쓰는
   몫이 보이고, 내 컴퓨터의 모델이면 무료예요. *균형*은 모든 줄을 검수하고, *빠르게*는 의심스러운 줄만 검수하고, *최고 품질*은 가장 좋은
   모델이 전부 맡아요.
4. **창은 닫아도 돼요.** 트레이 아이콘 뒤에서 계속해요. 한도를 다 쓰거나 인터넷이 끊기면 기다렸다가 스스로 이어 가고, 앱을 다시
   켜도 이어져요.
5. **완료.** 리소스팩이 `resourcepacks/`에 들어가 켜져 있고 게임 언어도 맞춰져 있어요. *게임에서 빼기*를 누르면 모든 파일이 원래대로
   돌아와요.

| | |
|---|---|
| ![시작하기 전에 보이는 줄 수와 시간과 가격](docs/images/start-ko.webp) | ![번역이 끝난 모드팩과 번역된 줄](docs/images/done-ko.webp) |
| ![런처마다 찾은 모드팩](docs/images/pick-ko.webp) | ![까닭과 함께 한 줄씩 보는 검수](docs/images/review-ko.webp) |

## 설치

- **Windows:** `moru_<버전>_x64-setup.exe`. 아직 코드 서명이 없어서 SmartScreen이 막을 수 있어요. *추가 정보 → 실행*을 눌러 주세요.
- **macOS:** Apple Silicon은 `moru_<버전>_aarch64.dmg`, Intel은 `moru_<버전>_x64.dmg`. Apple 개발자 서명이 없어서 처음 열 때
  막혀요. 시스템 설정 → 개인정보 보호 및 보안에서 *그래도 열기*를 눌러 주세요.
- **Linux:** 소스에서 빌드해 주세요(아래).

[다운로드 페이지](https://moru.gg/ko/download-app)나 [Releases](https://github.com/kunho-park/moru-app/releases)에서 받아요.
*moru 2*라는 이름으로 설치되고, 서명된 업데이트를 미리 받아 두었다가 앱을 다시 켤 때 설치해요. 번역하는 도중에는 하지 않아요.

AI가 하나 있어야 해요. 내 컴퓨터에 이미 있는 것을 찾아서 어떤 걸로 할지 물어봐요.

- **ChatGPT 요금제**(무료 포함): OpenAI의 공식 로그인
- **API 키:** OpenAI, Anthropic, Google Gemini, DeepSeek, xAI, Mistral, Groq, OpenRouter, Qwen, Kimi, GLM, MiniMax 등
- **내 컴퓨터의 모델:** Ollama, LM Studio, vLLM, llama.cpp, LiteLLM, 그리고 OpenAI 호환 서버

moru.gg 계정은 없어도 돼요. 디스코드로 로그인하면 나눈 번역에 내 이름이 붙어요.

### moru 1.x를 쓰고 있었다면

Electron으로 만든 moru 1.x는 1.6.0이 마지막이에요. moru 2는 따로 설치되는 앱이에요.

- 작업 · 설정 · API 키는 1.x에 남아요. moru 2에서 AI를 다시 연결해 주세요.
- 번역 메모리는 *설정 → 도구 모음 → 이전 모루의 번역 가져오기*에서 1.x의 `tm.sqlite3`를 골라 가져와요. Windows는
  `%LOCALAPPDATA%\moru\moru`, macOS는 `~/Library/Application Support/moru`에 있고, 원본은 바꾸지 않아요.
- 1.x로 번역해 둔 모드팩은 그 번역을 이어 써요. 이미 설치된 내 언어 문구는 번역된 것으로 봐요.
- 1.x 소스는 [`v1.4.0`](https://github.com/kunho-park/moru-app/tree/v1.4.0) 태그에 있어요.

## 번역 품질

- **무엇을 번역하는지 알고 시작해요.** 첫 줄을 보내기 전에 모드팩의 세계관과, 누가 어떤 말투로 말하는지부터 읽어요. 줄은 사람이 함께
  읽는 줄과 같이 보내요. 퀘스트는 챕터와, 설명은 그 아이템과, 표지판은 나머지 세 줄과요.
- **이름은 하나예요.** 이름부터 정하고 모든 파일에서 지켜요. 아이템 이름도, 그걸 가져오라는 퀘스트도, 설명하는 책도 같은 표기를 써요.
  마인크래프트와 모드에 이미 있는 이름이 먼저고, 그다음이 moru.gg 공용 용어집이에요. 내 용어집은 언제나 우선이에요.
- **두 번 읽어요.** 검수하는 모델들이 장면을 통째로 원문과 맞대어 읽고 뜻 · 이름 · 말투를 고쳐요. 묻지 않고 바로 반영하고, 고친 것은 하나하나
  보고 되돌릴 수 있어요.
- **코드는 그대로예요.** `%s`, `§a`, `$(item)` 같은 것은 번역 전에 빼 두었다가 제자리에 돌려놓아요. 파일에 넣을 수 없는 번역은 게임에
  넣지 않고, 그 줄은 원문으로 두고 목록에 보여 줘요.
- **있는 번역은 살려요.** 모드나 리소스팩에 이미 있는 번역은 다시 하지 않아요. 모드팩이 업데이트돼도 바뀌지 않은 줄은 번역이 그대로 남아요.
  다른 사람이 moru.gg에 올린 번역도 이어 써요.

*검수하기*에서는 살펴볼 만한 줄을 하나씩 또는 표로 봐요. 고치거나, 그대로 두거나, 다시 번역하거나, 용어를 한꺼번에 바꿀 수 있어요. *고친 줄
반영하기*를 누르면 게임과 moru.gg에 함께 반영돼요.

## 비용

- 시작 화면의 금액은 상한이에요. 호출을 보내기 전에 최대로 들 수 있는 돈을 잡아 두고 실제로 쓴 만큼 정산해요. 실패했어도 과금된 몫은 세요.
  다음 호출이 상한에 들어가지 않으면 멈추고 물어봐요.
- 구독 한도가 돈으로 바뀌는 일은 없어요. 한도를 다 쓰면 풀릴 때까지 기다리고, 원하면 다른 AI로 이어 가요.
- 단가를 모르면 무료가 아니라 *단가 미확인*이라고 해요. 상한을 지킬 수 없는 모델은 상한을 건 채로 시작할 수 없어요.
- *느긋하게*를 켜면 Anthropic이나 OpenAI의 배치 API로 보내서 약 반값이에요. 최대 하루가 걸릴 수 있어요.
- 호출 도중에 앱이 강제로 꺼지면 그 비용이 기록에서 빠질 수 있어요. 정확한 금액은 제공자의 사용 내역에서 확인해 주세요.

## 나누기

*moru.gg에 나누기*가 켜져 있으면 끝난 번역이 저절로 올라가요. 리소스팩, 모드팩 폴더에 덮어쓸 파일, 그리고 어느 줄이 어떤 원문에서 나왔는지
적은 [`moru.lock`](docs/moru-lock.md)이에요. 모드팩 이름 · 버전 · 마인크래프트 버전 · 로더는 런처에 기록된 대로 보내요. 모드마다 번역도 따로
나눠서, 같은 모드를 쓰는 다른 모드팩에서도 쓸 수 있어요. 모드팩 이름이 없는 폴더는 이름을 정하기 전까지 올라가지 않고, 나누기를 끈 작업은
아무것도 보내지 않아요.

맵은 번역한 줄과 글자를 바꾼 그림만 올라가고 맵과 원문은 올라가지 않아요. 같은 맵을 가진 사람은 앱이나 맵 페이지에서 번역된 사본을 바로 만들고, 다른 버전이면 몇
줄이 맞는지 보여 준 다음 나머지만 번역해요.

## 모드팩 속 글

모드 언어 파일, FTB Quests(구형 SNBT/NBT, 1.20 챕터, 1.21.1 언어 표), BetterQuesting · Heracles · Vault Hunters 퀘스트, Patchouli ·
Tinkers' Construct 책, GuideME 가이드(AE2와 애드온) · Oracle Index 책(Oritech), KubeJS 표시 문구, Origins, Puffish Skills, FancyMenu
화면, Darkhax 로딩 팁, 발전 과제, `tellraw` · 제목 · 보스바, 노획물 목록과 구조물의 글(아이템 이름 · 설명, 책, 표지판, 독서대, 이름 붙은
몹)을 1.21 전후 폴더 이름 모두에서 옮겨요.

ID · 명령 · 동작은 그대로 두고, 스크립트가 실행될 때 조합되는 문구는 직접 볼 수 있게 목록에 남겨요. 모드 jar나 ZIP에서 나온 서버 문구는 번역
데이터팩에 담아요. 전역 로더(OpenLoader, Paxi, Global Packs)가 있으면 그 폴더에, 없으면 월드마다 `datapacks/`에 넣어요. 이미 만들어진
구조물의 글은 그대로예요. 모드가 자기 코드로 만드는 글은 리소스팩으로 바꿀 수 없어서, 어떤 모드에 있는지만 알려 줘요.

jar는 풀지 않고 메모리에서 읽고, 모드팩 폴더에는 아무것도 쓰지 않아요. 번역을 넣을 때 바뀌는 파일은 먼저 복사해 두고, 게임이 켜져 있는 동안에는
쓰지 않아요.

## 맵 속 글

- 표지판, 쓴 책과 그 지은이, 깃펜 책, 아이템이 있을 수 있는 모든 곳(상자, 겹쳐 넣은 셜커 상자와 꾸러미, 액자, 몹, 주민 거래, 플레이어
  인벤토리)의 아이템 이름과 설명, 몹과 상자 이름, 글자 표시
- 명령 블록 · 명령 블록이 든 광산 수레 · 함수에서 명령어가 보여 주거나 이름 붙이는 글(`tellraw`, `title`, `bossbar`, `scoreboard`,
  `team`, `say`, `give`, `summon`, `setblock`, `data`, `dialog` …)
- 맵의 데이터팩, 맵 이름, 점수판과 화면 옆에 뜨는 이름, 보스바, 명령어 저장소
- `resources.zip`의 언어 파일, 엔딩 글, 만든 사람들의 제목, 스플래시, 팩 설명. 맵이 만든 글꼴에 번역문의 글자가 없으면 게임의 기본 글자로
  보여 줘요

어느 명령 블록이 어느 함수를 부르는지 따라가서 대사를 들리는 순서대로 묶어 번역하고, 검수에서는 그 줄이 맵 어디에 나오는지 보여 줘요. 색이 여러
개인 문장도 한 줄이고, 조각이 시작하는 자리에 표시가 있어요(`Find the <2>Golden Key`). 한 글자씩 찍히는 대사도 한 줄로 번역하고, 맵이
정한 박자와 소리 그대로 찍혀요. 표지판이나 책 페이지에 다 들어가지 않는 번역은 모델이 줄이고, 검수에서 고칠 때는 표지판 · 책 · 채팅이 게임에서
보이는 모습이 바로 옆에 나와서 어디가 잘리는지 보여요.

`@e[name="Guide"]`처럼 명령어가 찾는 이름은 명령어에서도 함께 바꾸고, 함께 바꿀 수 없는 곳이 하나라도 있으면 원문으로 두고 까닭과 함께 보여
줘요. 선택자 · 점수 · 좌표 · ID는 바꾸지 않아요.

글이 언어 파일에 들어 있는 맵은 *리소스팩만 저장*으로도 충분해요. 원본 맵을 그대로 두고 켜면 되고, 서버에서도 보여요.

사본은 맵 이름을 따고, 번역한 글이 없는 청크는 원본과 바이트까지 같아요. 원본 맵은 읽기만 해요. 마인크래프트에서 닫아 둔 맵이어야 하고, 1.2 이후
버전으로 저장한 맵만 읽어요. 베드락 월드는 읽을 수 없어요.

## 그림 속 글자

맵의 벽에 걸린 그림, 모드팩의 메뉴 단추, 안내서의 그림에 그려진 글자도 번역해요. 그림을 볼 수 있는 모델이 읽고, 다른 줄과 함께 번역하고
검수한 다음, 원래 글자를 지운 자리에 비슷한 글꼴 · 색 · 기울기로 다시 그려요. 로고와 숫자, 나머지 픽셀은 그대로예요. 글꼴은 그 언어에 맞는 것을
처음 쓸 때 받아요.

맵은 사본에, 모드팩은 리소스팩과 덮어쓸 파일에 들어가요. 모드팩의 그림은 대부분 다른 사람의 작품이라 moru.gg에는 올라가지 않아요. 시작
화면에서 그림을 뺄 수 있어요.

## 명령줄

- `moru translate 모드팩/폴더 --target ko_kr --model …`로 모드팩이나 맵(폴더 · ZIP)을 번역해요. 맵의 사본은 `--out`에 저장하고, `.zip`으로
  끝나면 ZIP으로 만들어요. 번역이 끝나면 다른 모델이 처음부터 끝까지 읽고 고쳐요. 모델은 `--review-model`로 골라요. `--review flagged`면
  검사에 걸린 줄만 읽고, `--review off`면 읽지 않아요. 멈춘 작업은 `moru translate --resume 작업ID`로 이어서 해요.
- `moru review 작업ID list --filter failed`로 손볼 줄을 봐요. `replace`와 `edit`는 미리 보고, `apply`로 저장하고 `undo`로 되돌려요.
  `moru review 작업ID --all`이면 모델이 끝난 번역을 처음부터 끝까지 읽고 고쳐요.
  `moru review 작업ID export 폴더`는 게임에 넣을 압축 파일을 만들어요.
- `moru publish 작업ID --name "모드팩 이름"`으로 검수한 파일을 올려요.
- `moru tm import-v1 [tm.sqlite3]`로 1.x의 번역 메모리를 가져와요.

앱에서는 *설정 → 도구 모음*에 같은 기능이 있어요.

## 빌드

코어와 `moru` 명령은 Rust(버전은 `rust-toolchain.toml`), 화면은 [bun](https://bun.sh)을 써요.

```sh
cargo test
cargo run -p moru-cli -- golden check                           # 1.4.0이 낸 결과와 비교
cargo run --release -p moru-cli -- scan 모드팩/폴더 --timings
cargo run -p moru-cli -- translate 모드팩/폴더 --target ko_kr --model anthropic/claude-sonnet-4-5
(cd app && bun install && bun x tauri dev)                       # 네이티브 앱. bun run dev는 화면만 열어요
```

```
crates/moru-core/   스캔, 파서, 맵, 자리표시자, 배치, 검증, 내보내기, moru.lock
crates/moru-translate/  번역 레인: 프롬프트, 재시도, 일시정지와 이어하기
crates/moru-cli/    moru 명령
crates/moru-wasm/   moru.gg에서 공유된 맵 번역을 브라우저로 적용
app/                Tauri 네이티브 앱과 Svelte 화면
design/             moru.gg와 같이 쓰는 색 · 글꼴 토큰
golden/             1.4.0이 입력 수백 개에 낸 결과. Rust 테스트가 이것과 비교해요
contracts/          web-api.yaml, 앱과 moru.gg 사이의 API
```

## 버그 · PR

[Issues](https://github.com/kunho-park/moru-app/issues)나 [디스코드](https://discord.gg/UBkvjNgvYX)에 남겨 주세요. 오류 원문 메시지와 모드팩
이름 · 버전이 있으면 훨씬 빨리 찾아요.

PR 전에는 `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `app/`에서 `bun run check`와
`bun run test`를 돌려 주세요.

## 스페셜 땡스

모루를 만드는 동안 의견을 나누고 처음의 틀을 함께 다져 준 분들이에요.

- [TheOnlyMann](https://github.com/TheOnlyMann): 맵 번역
- [StrawberrySushi_](https://github.com/Strawberry-Sushi): 모드팩 번역

## 라이선스

[MIT](LICENSE)
