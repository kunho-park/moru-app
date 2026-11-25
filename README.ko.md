<div align="center">

<img src="docs/images/icon.png" width="128" alt="">

# moru

마인크래프트 모드팩을 원하는 언어로 번역해요.

[![Release](https://img.shields.io/github/v/release/kunho-park/moru-app?sort=semver)](https://github.com/kunho-park/moru-app/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/kunho-park/moru-app/total)](https://github.com/kunho-park/moru-app/releases)
[![License](https://img.shields.io/github/license/kunho-park/moru-app)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-moru-5865F2?logo=discord&logoColor=white)](https://discord.gg/UBkvjNgvYX)

**[다운로드](https://github.com/kunho-park/moru-app/releases/latest)** · [moru.gg](https://moru.gg) · [디스코드](https://discord.gg/UBkvjNgvYX) · [English](README.md)

</div>

<br>

![모드팩을 스캔한 moru 1.4.0 화면](docs/images/scan.png)

모드팩에서 번역할 텍스트(모드 언어 파일, 퀘스트 북, 가이드북, KubeJS 아이템 이름)를 찾아 LLM으로 번역하고, 게임에 바로 넣을 수 있는
리소스팩으로 묶어 줘요. 필요한 팩이면 덮어쓰기 파일도 같이 나와요. 다 된 번역은 [moru.gg](https://moru.gg)에 올려서 누구나 받을 수 있어요.

## 지금 상태

- **1.4.0**: 지금 설치해서 쓰는 앱이에요([Releases](https://github.com/kunho-park/moru-app/releases/latest)). 영어를 한국어, 일본어, 중국어로
  번역해요. 소스는 [`v1.4.0`](https://github.com/kunho-park/moru-app/tree/v1.4.0) 태그에 있어요.
- **main**: 다음 버전이에요. Rust로 새로 만들고 있고, 어떤 언어든 어떤 언어로든 번역하고, 채팅으로 "이 모드팩 번역해 줘"라고 시키는 앱이 될
  거예요. 스캔은 jar를 디스크에 풀지 않고 메모리에서 바로 읽어요. jar 300개(440 MiB) 테스트 팩에서 1.4.0은 5.6초가 걸리고 모드팩 안에
  260 MB를 풀어 놓지만, main은 0.05초에 끝나고 아무것도 쓰지 않아요.

## 1.4.0 쓰기

Windows는 `.exe`, macOS는 Apple Silicon용 `.dmg`예요. macOS 빌드는 Apple 개발자 서명이 없어서 처음 열 때 막혀요. 시스템 설정 → 개인정보
보호 및 보안에서 '그래도 열기'를 누르면 되고, 자동 업데이트가 안 되니 새 버전은 Releases에서 받아 주세요.

모델이 하나 있어야 해요.

- API 키: OpenAI, Anthropic, Google Gemini, DeepSeek, xAI, OpenRouter
- 이미 로그인한 구독: Claude Code, Codex, Gemini CLI(Antigravity)
- 내 컴퓨터의 서버: Ollama, 또는 LM Studio나 vLLM 같은 OpenAI 호환 서버

모델 없이 손으로 번역할 수도 있어요.

모드 언어 파일, FTB Quests · BetterQuesting · Heracles · Vault Hunters 퀘스트, Patchouli · Tinkers' Construct 책, KubeJS 아이템 이름,
Origins, Puffish Skills까지 찾아요. 모드가 자바 코드에 직접 넣어 둔 문구는 언어 파일로는 바꿀 수가 없어서, 번역하는 척하지 않고 목록으로
따로 보여 줘요.

- `%s`, `§a`, `$(item)` 같은 서식 코드는 번역 전에 빼 두었다가 그대로 돌려놓아요.
- 용어사전과 번역 메모리로 용어를 맞추고, moru.gg에 모인 커뮤니티 용어도 받아 와요.
- 모드팩이 업데이트되면 원문이 그대로인 줄은 예전 번역을 쓰고, 바뀐 줄과 새 줄만 보내요.
- 중간에 멈춰도 끝난 부분은 남아 있어서 이어서 번역하면 돼요. 여러 모드팩을 대기열에 넣고 차례로 돌릴 수도 있어요.
- 검수는 실패하거나 경고가 난 줄부터 보고, 직접 고치거나 다시 번역해요.
- 결과물은 리소스팩과 덮어쓰기 파일(KubeJS, FTB Quests, config)이에요. 덮어쓰기 파일은 필요할 때만 나오고, 아이템 이름 옆에 원문을 같이
  적은 버전도 만들 수 있어요.
- 앱에서 바로 moru.gg에 올려요. 디스코드로 로그인해도 되고 로그인 없이 올려도 돼요.

## main 빌드

코어와 `moru` 명령은 Rust(버전은 `rust-toolchain.toml`), 화면은 [bun](https://bun.sh)을 써요.

```sh
cargo test
cargo run -p moru-cli -- golden check                           # 1.4.0이 낸 결과와 비교
cargo run --release -p moru-cli -- scan 모드팩/폴더 --timings
cargo run -p moru-cli -- translate 모드팩/폴더 --target ko_kr --model anthropic/claude-sonnet-4-5
(cd app && bun install && bun x tauri dev)                       # 네이티브 앱. bun run dev는 화면만 열어요
```

```
crates/moru-core/   스캔, 파서, 자리표시자, 배치, 검증, 내보내기, moru.lock
crates/moru-translate/  번역 레인: 1.4.0의 프롬프트, 재시도, 일시정지와 이어하기
crates/moru-cli/    moru 명령
app/                Tauri 네이티브 앱과 Svelte 화면
design/             moru.gg와 같이 쓰는 색 · 글꼴 토큰
golden/             1.4.0이 입력 수백 개에 낸 결과. Rust 테스트가 이것과 비교해요
contracts/          web-api.yaml, 앱과 moru.gg 사이의 API
```

번역마다 [`moru.lock`](docs/moru-lock.md)이 남아요. 어느 줄이 어떤 원문에서 나왔는지, 모델 · 번역 메모리 · 사람 중 누가 썼는지를 적어 둔
파일이에요. 작업 기록과 내보내기 폴더(ZIP 옆)에 남고, moru.gg에 올릴 때는 별도 파일로 함께 올라가요. 게임에 넣는 리소스팩에는 들어가지 않아요.

**모델 연결:** 첫 실행의 *연결 방법* 또는 사이드바의 *모델*에서 **ChatGPT로 계속**을 눌러요. [OpenAI 공식 로그인](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)에서 모루의 플랜 사용을 허용한 뒤, 그 계정에 표시된 모델을 대화·번역 역할에 지정해요. 사용량은 [ChatGPT 설정](https://chatgpt.com/settings/usage)에서 관리하며, 한도가 차도 API 키로 자동 전환하지 않아요. Claude는 다른 API 제공자처럼 Anthropic API 키로 연결해요. 유료 모델과의 대화는 모델마다 한 번만 확인하고, *설정 → 모델 → 대화 허용 모델*에서 취소할 수 있어요. 로컬 모델은 묻지 않아요. Discord 로그인은 moru.gg 계정으로, 모델 연결과 별개예요.

**CLI 기능을 앱에서 쓰기:** 사이드바 *도구 모음* 또는 `/도구`에서 CLI의 44개 실행 항목을 검색해요. 파일과 폴더는 운영체제 창에서 고르고, 일반 출력과 진단 출력은 따로 저장할 수 있어요. `auth login --no-browser`는 공식 ChatGPT 로그인 링크를 복사해 여는 방식이에요. 스크립트 시험 작업은 유료 모델로 이어서 실행하거나 공개할 수 없어요.

**프리뷰 0.1.3:** 첫 설정은 연결 방법 → 모루 계정 → 모델 선택 → 첫 번역 순서예요. Discord 로그인은 건너뛰어도 되고, 브라우저에서 기다리는 중이라도 취소하거나 계정 창을 닫을 수 있어요. `/모드팩`에서 CurseForge·Modrinth·Prism·MultiMC 인스턴스를 찾거나 `팩 이름 번역해줘`라고 입력하세요. 런처를 옮겼다면 *런처 폴더 설정*에서 위치를 고르면 돼요. 기존 한글은 키별로 보존하고 누락·빈 값·원문 복사·명백한 영어 문장만 다시 번역해요.

왼쪽에서 작업을 고르면 가운데에는 준비 단계와 작업자의 실제 요청·응답이, 오른쪽에는 파일별 진행이 나와요. 모델에 첫 문장을 보내기 전에도 일시정지하거나 중지할 수 있어요. *검수*에서 줄을 골라 찾기·바꾸기와 용어 교체 결과를 미리 보거나 모델에게 제안을 요청하세요. 전부 또는 고른 제안만 적용하고 되돌릴 수 있어요.

일반 리소스팩과 덮어쓰기 파일이 둘 다 필요한 팩은 `moru.lock`과 함께 내보내요. 파일과 폴더 이름은 게임의 리소스팩 목록에 보이는 그대로 `<팩 이름> 한글패치 <버전>.zip`, `… 덮어쓰기.zip`이고, 다른 언어는 그 언어 이름을 써요(`<팩 이름> 日本語 <버전>.zip`). 원문을 함께 표시하려면 *원문 병기*, 모드의 에셋 네임스페이스별로 따로 설치할 ZIP이 필요하면 *모드별 리소스팩*을 추가하세요. 내보낼 때 고른 옵션으로 나중에 공개할 파일이 줄어들지는 않아요.

새로 설치하면 검증된 번역 자동 공개와 지원되는 보고가 켜져 있어요. *모루 참여*에서 끄거나, 시작하기 전에 이번 작업의 공개만 끄세요. 비공개로 시작한 작업은 일시정지하거나 앱을 다시 열어도 번역과 보고를 자동 전송하지 않아요. 공개 선택을 기록하지 않은 이전 작업도 비공개예요. 예제·모의 작업은 공개하지 않으며, 유료 모델에 이미지를 보낼 때는 따로 확인해요. 설치형 프리뷰는 `https://moru.gg`를 사용해요.

**프리뷰 0.1.4 — 기존 작업 다시 올리기:** 0.1.3에서 `source files cannot be translated or installed` 때문에 공개하지 못했다면 원본 모드팩 폴더와 작업을 그대로 두고 업데이트하세요. *지난 작업*에서 해당 번역을 열고 *올리기*를 누르면 돼요. 모델을 다시 부르지 않고 검증된 번역만 올려요. 제외 파일 수는 앱의 게시 결과에 남고, 부분 번역은 팩 전체의 번역률을 보내지 않아요. 같은 버전에 다시 올려도 기존 게시글의 설명과 변경 기록을 덮어쓰지 않아요. 원문이 달라졌다면 먼저 다시 번역해요.

**프리뷰 0.1.5 — 번역 속도와 내보내기:** *설정 → 모델 → 모델별 추론 강도*에서 Luna처럼 단계를 지원하는 모델을 `낮음` 등으로 고르면 바로 저장돼요. 같은 제공자·모델이면 여러 역할이 설정을 공유하고, 다른 제공자의 같은 이름 모델은 따로 저장해요. `모델 기본값`은 강도를 지정하지 않아요. 이미 시작한 번역은 일시정지 후에도 시작 때의 값을 유지해요.

*설정 → 일반 → 짧은 줄 묶어 번역*은 새 작업에서 기본으로 켜져 있어요. 같은 파일의 짧은 독립 문구만 한 요청에 최대 60줄까지 묶어요. 긴 문장과 번호로 이어지는 문구는 기존 방식으로 처리하고, 자리표시자·누락·번역 검사는 생략하지 않아요. 완료 화면의 *모델 호출*은 실제 요청 수이고 *작업자 대화 기록*은 보관 중인 미리보기 수예요.

직접 *출력 폴더 고르고 내보내기*를 하면 저장을 마친 뒤 결과 파일이 들어 있는 하위 폴더가 파일 탐색기에서 자동으로 열려요. 번역 완료 시 자동 저장은 탐색기를 열지 않아요. 탐색기 실행만 실패했다면 파일은 이미 저장됐어요. 화면의 경로 또는 *폴더 열기*로 다시 열면 돼요.

**프리뷰 0.1.6 — 막힘 없는 공개와 같은 이름 표기:** 실패하거나 끝나지 않은 줄이 있어도 완료한 작업은 바로 공개할 수 있어요. 그런 줄은 원문으로 남고, 공개 화면과 게시 결과에 *원문 유지 N줄*로 보여요. 완료 화면의 *실패한 N줄 다시 번역*은 실패한 줄만 다시 번역하며 진행 상황을 보여 주고, 중간에 멈출 수 있어요. 검증을 통과한 번역만 저장하고, 유료 모델이면 줄 수와 예상 비용을 한 번 물어요. 이미 올린 번역을 고쳤다면 *변경 사항 올리기*로 같은 게시글에 새 판을 올려요.

번역을 시작하면 `Better Blockz: …`처럼 여러 줄의 라벨로 되풀이되는 이름의 표기를 먼저 한 번 정하고(*이름 표기 통일*), 모든 묶음과 이어서 번역·다시 번역에 같은 표기를 써요. 이미 번역한 작업은 *검수 → 표기 통일*에서 이름마다 쓸 표기를 골라 모델 호출 없이 한 번에 바꾸고 되돌릴 수 있어요. 용어집과 다른 표기는 경고로만 남고 수정을 막지 않아요.

모델에 참고로 주는 마인크래프트 기본 이름은 블록·아이템·몹·효과·마법 부여·생물 군계뿐이고, 메뉴와 설정 문구는 주지 않아요. 검수에서 고치면 몇 초 안에 자동 저장본을 다시 만들어요. 직접 내보낸 파일은 그대로 둬요. 0.1.5에서 만든 작업을 열면 자동 저장본을 한 번 다시 만들어요. 새 이름을 쓰고, ZIP 안에는 `moru.lock`을 넣지 않아요.

공개할 때는 런처(CurseForge, Modrinth, Prism/MultiMC)에 기록된 모드팩 이름·버전·마인크래프트 버전·로더를 1.4.0처럼 보내요. 그냥 `.minecraft`처럼 모드팩 이름이 없는 폴더는 공개하지 않아요.

로컬 모델로 공개 없이 번역하면 묻지 않고 바로 시작해요. 그 밖에는 모델, 보낼 줄 수, 예상 비용, 공개할 곳을 한 번만 물어요. 런처 목록에서 고르거나 대화에서 이름을 말한 모드팩은 바로 확인하고, 목록에 모드팩 이름·버전·로더를 보여요. 번역 중에는 작업 줄을 모드나 폴더 이름으로 보여 주고, 남은 시간과 분당 줄 수를 보여요. *검수*는 번역을 일시정지하거나 멈추거나 마치면 열려요. 검수 문제는 앱 언어로, 자리표시자는 원문처럼(`%1$s`) 보여요.

`moru translate`는 언어 쌍과 용어집이 같으면 검증을 마친 번역을 다시 써요. 메모리를 쓰지 않으려면 `--no-tm`을 붙여요.
1.4.0의 메모리는 `moru tm import-v1`으로 가져와요. 다른 곳에 복사해 뒀다면 `tm.sqlite3` 경로를 넘겨주세요.
원본은 그대로 두고 새 `memory.sqlite3`에 없는 번역만 넣어요. 원본은 Windows에서 `%LOCALAPPDATA%\moru\moru`,
macOS에서 `~/Library/Application Support/moru`에 있어요.

`moru review 작업ID list --filter failed`로 실패한 줄을 봐요. `replace`와 `edit`는 바꾸기 전후를 보여주고, `apply`로 적용한 묶음은 `undo`로 되돌릴 수 있어요. `moru review 작업ID export 폴더`는 게임에 넣을 압축 파일과 짧은 이름에 원문을 병기한 버전을 만들어요. `moru publish 작업ID --name "모드팩 이름"`으로 검수한 파일을 올려요. 실패하거나 끝나지 않은 줄은 원문으로 남겨 올려요.

**모드팩 속 문구:** FTB Quests의 구형 개별 SNBT/NBT와 외부 TXT, 1.20 챕터, 1.21.1 언어 표를 구분해요. FancyMenu 버튼·메뉴, Darkhax 로딩 팁, 데이터팩 대사·액션바·보스바·발전 과제, KubeJS 표시 문구도 옮겨요. ID·명령·클릭 동작은 그대로 두고, 스크립트가 실행될 때 조합되는 문구는 스캔의 직접 확인 목록에 남겨요. 모드 jar나 데이터팩 ZIP에서 나온 서버 문구는 `overrides/moru-world-datapacks/moru-translation` 폴더를 월드의 `datapacks/`에 복사해 원본보다 높은 우선순위로 켜 주세요.

**일반 번역과 별도로 고르는 작업:**
- `/월드`: 닫아 둔 Java 월드나 압축을 푼 백업에서 표지판 양면·독서대의 책·디스플레이·액자 아이템 이름과 설명을 찾아요. 직접 고치거나 모델 제안을 검수한 뒤 선택한 문구만 **새 세이브 복사본**에 넣어요. 외부 청크나 지원하지 않는 압축은 그대로 복사하고 개수를 표시해요.
- `/이미지`(베타): 가능한 정지 PNG를 골라요. 직접 영역과 번역을 입력하면 모델 없이 쓸 수 있어요. 비전 모델로 글자를 읽거나 이미지 모델로 다시 그릴 때는 **각각 1회만** 보내고, 유료 모델이면 그때마다 확인해요. 글자 상자는 로컬에서 그려요. 다시 그리기는 가로·세로 각각 1,024px 이하로 제한하고 확대·축소하지 않아요. 두 방식 모두 원본 크기와 선택 영역 밖 픽셀을 보존해요. 별도 ZIP으로 저장한 뒤 원본 리소스팩보다 위에서 켜 주세요. 월드와 이미지 결과는 moru.gg에 자동 공개하지 않아요. 수정하거나 외부 모델에 보낼 권한이 있는 이미지만 선택해 주세요.

## 버그 · PR

[Issues](https://github.com/kunho-park/moru-app/issues)나 [디스코드](https://discord.gg/UBkvjNgvYX)에 남겨 주세요. 오류 원문 메시지와 모드팩
이름 · 버전이 있으면 훨씬 빨리 찾아요.

PR 전에는 `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `app/`에서 `bun run check`와
`bun run test`를 돌려 주세요.

## 라이선스

[MIT](LICENSE)
