# Moru (모루)

Minecraft 모드팩 번역 도구 — DSPy 번역 엔진 + Electron 데스크톱 앱.

웹 커뮤니티: https://moru.gg

## 구조

- `engine/` — Python 3.13 번역 엔진 (DSPy) + FastAPI 로컬 서버. `uv`로 관리.
- `desktop/` — Electron + React 데스크톱 앱. `bun`으로 관리.
- `contracts/` — OpenAPI 계약: `engine-api.yaml` (engine↔desktop), `web-api.yaml` (desktop↔web, 공개 계약 원본).
- `crates/` — 다음 앱(moru-next)의 Rust Cargo 워크스페이스: `moru-core`(엔진을 모듈별로 옮긴 번역 코어), `moru-cli`(`moru` 명령).
- `golden/` — Python 엔진이 낸 정답(자리표시자 · 배치). `engine/tools/golden_dump.py`가 만들고 Rust 테스트가 바이트 단위로 맞춘다.

## 개발

```bash
cd engine
uv sync
uv run python -m moru_engine.cli scan ./test/modpack
uv run pytest
```

Rust 워크스페이스(툴체인은 `rust-toolchain.toml`):

```bash
cargo test
cargo run -p moru-cli -- golden check            # golden/ 전부를 Rust 이식으로 다시 계산해 비교
(cd engine && uv run python tools/golden_dump.py) # 엔진 동작을 바꿨다면 golden/ 다시 만들기
```

## 릴리스

```bash
scripts/bump-version.sh 0.2.0 --tag   # desktop/engine 버전 동기 + 커밋 + v0.2.0 태그
git push origin main v0.2.0
```

태그 push가 `.github/workflows/release.yml`을 트리거 — 각 OS 러너에서
PyInstaller onedir 사이드카 빌드 → `desktop/resources/engine/` 스테이징 →
`/health` 스모크 → electron-builder가 Windows NSIS `.exe` + macOS `.dmg`를
GitHub Release 초안에 게시한다. 초안을 publish해야 electron-updater가 집어간다.

- macOS는 Apple Developer ID 미보유 시 ad-hoc 서명 dmg (우클릭 → 열기 필요,
  자동 업데이트 제외). 서명하려면 `CSC_LINK`/`CSC_KEY_PASSWORD` secrets 추가.
- PR/CI: `.github/workflows/ci.yml` — 엔진 pytest, 데스크톱 typecheck+build,
  PyInstaller 패키징 스모크(`/health` + 번들 데이터 검증).

## 라이선스

MIT
