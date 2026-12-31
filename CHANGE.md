# Orbital Core 변경 이력 (CHANGE.md)

본 문서는 `discord-bot-orbital` 저장소의 Public 릴리즈 이력과 과거 Private 아카이브 개발 이력을 최신순으로 기록합니다.

---

## Public Release History (SHA-256)

### 2026-12-31

#### feat(security): 사용자·역할 ID 기반 화이트리스트 접근 제어 구현
- **핵심 변경:** 다사용자 환경 접근 통제를 위해 `ORBITAL_ALLOWED_USERS` / `ORBITAL_ALLOWED_ROLES` 환경변수 기반 화이트리스트 구현 (미설정 시 전체 허용 하위 호환)
- **전 경로 적용:** 슬래시 커맨드(`command_check`), `/session` 자동완성, 일반 채팅/콜사인/Reply, 이모지 리액션(60초 멤버 역할 캐시), 대화형 질문 UI 버튼/드롭다운
- **응답 정책:** 슬래시·질문 UI 버튼은 비공개(Ephemeral) 거절 안내, 일반 채팅·리액션은 무응답 무시, `/status`에 설정 현황 표시 및 단위 테스트 5종 추가
- **주요 파일:** `src/config.rs`, `src/bot/routing.rs`, `src/bot/mod.rs`, `src/bot/handler.rs`, `src/bot/question_ui.rs`, `src/bot/commands/ask.rs`, `src/bot/commands/session.rs`, `src/bot/commands/status.rs`, `.env.template`, `README.md`

### 2026-12-30

#### `[v2 Public]` feat: Orbital Core v2 (Rust) initial public release
- **핵심 변경:** SHA-256(`--object-format=sha256`) 객체 형식 기반 단일 클린 루트 커밋으로 Public 저장소 최초 발행
- **주요 기능:** 3-에이전트 통합 런타임(Antigravity · Codex · OpenCode), 전 에이전트 `*_PATH`/`*_MODEL` 대칭 설정, 콜사인/Reply/이모지 스마트 라우팅, Delta 핸드오프 원장, 채널 실행 락(`ChannelExecutionGate`), 무음 로그 스레드 및 자동 보관, 대화형 질문 UI(`orbital-question`), `FenceTracker` 마크다운 정규화 및 산출물 자동 첨부, 내장 자동 업데이터, 단위 테스트 68종 포함
- **보안·정리:** 과거 개발 이력 및 내부 설정·런타임 파일과 완전히 분리된 클린 스냅샷으로 초기화

---

## Archive Development History (2026-10-02 ~ 2026-12-29)

> 아래 이력은 Public 전환 이전 Private 개발 저장소(`v1 Python` ➔ `v2 Rust`) 기간의 주요 변경 기록을 민감 정보(토큰·내부 IP·내부 호스트/VM 번호·개인/사내 식별자 등)를 완전히 배제한 상태로 보존한 아카이브입니다. 표기된 단축 해시는 과거 Private 아카이브 저장소 기준입니다.

### 2026-12-29

#### `[316f285]` chore(security): Public 전환 대비 설정·테스트·문서 익명화 및 런타임 파일 추적 해제
- **핵심 변경:** Public 전환 준비를 위해 설정 템플릿·문서·단위 테스트 내 사내명·개인명·실제 Discord ID를 일반 더미 값으로 치환하고 불필요한 런타임 디렉토리 추적을 해제
- **주요 파일:** `.env.template`, `docker-compose.yaml`, `CHANGE.md`, `src/bot/context.rs`, `src/bot/routing.rs`, `src/orchestrator/*`

#### `[31f5a5d]` docs(readme): 상단 배너 이미지 추가·GFM 가독성 개편 및 systemctl --user 가이드 추가
- **핵심 변경:** `assets/orbital-banner.png` 상단 배치, 유니코드 불릿을 표준 GFM 목록/표로 개편, 비-root 개발 서버용 `systemctl --user` 데몬 등록 가이드 추가
- **주요 파일:** `README.md`, `assets/orbital-banner.png`

---

## 2026-12-23

### `[80339a9]` feat(config): 전 에이전트 PATH·MODEL 환경변수 통일 및 가이드 문서 최신화
- **핵심 변경:** `AGY_PATH`/`AGY_MODEL`, `CODEX_PATH`/`CODEX_MODEL`, `OPENCODE_PATH`/`OPENCODE_MODEL` 3종 에이전트 환경변수 규격을 완전히 통일하고 모델 적용 우선순위(`채널별 /session model > .env (*_MODEL) > 각 CLI 자체 기본 설정`)를 일관 적용
- **주요 내용:** `Config::default_model_for` 및 단위 테스트 추가, `AntigravityAdapter`/`CodexAdapter` 기본 모델 생성자 통일, `/status`·`/session list`·`/session model` 대칭 표시, `.env.template`·`README.md`·`CHANGE.md` 최신화, `.gitignore`에 `.omo/` 추가
- **주요 파일:** `src/config.rs`, `src/adapters/antigravity.rs`, `src/adapters/codex.rs`, `src/main.rs`, `src/bot/routing.rs`, `src/bot/commands/status.rs`, `src/bot/commands/session.rs`, `.env.template`, `.gitignore`, `README.md`, `CHANGE.md`

### `[0921bc0]` feat(multi-agent): OpenCode 어댑터·채널 실행 락·협업 커맨드 원장 일원화·세션 모델/원장 UX 구현
- **핵심 변경:** 멀티 모델 세션 2단계 4개 축(A~D) 통합 구현
- **주요 내용:** `OpenCodeAdapter`(`opencode 1.18.10` JSONL 파서·토큰 누적·오류 팁), `ChannelExecutionGate` 채널 단위 직렬화 락, 공통 `runner.rs` 신설 및 `/collaborate`·`/broadcast`·`/dispatch` 원장·무음 스레드·세션 ID 저장 일원화, `/session ledger`·`/session model`·OpenCode 세션 ID 자동완성, `/status` 락/원장/모델 표시
- **주요 파일:** `src/adapters/opencode.rs`, `src/bot/runner.rs`, `src/orchestrator/channel_lock.rs`, `src/orchestrator/session.rs`, `src/bot/commands/*`, `src/bot/handler.rs`

### `[0139a99]` fix(markdown): 3-백틱 중첩 마크다운 깊이 추적 및 EOF 미닫힘 산출물 보존
- **핵심 변경:** 공통 `FenceTracker` 상태 머신을 도입해 동일 3-백틱 `markdown`/`md` 중첩 블록의 조기 종료 방지 및 EOF 미닫힘 코드블록 산출물 보존
- **주요 파일:** `src/bot/webhook.rs`, `src/bot/deliverables.rs`, `src/orchestrator/handoff.rs`

### `[a6c288a]` fix(markdown): 중첩 백틱 코드블록·평문 백틱·링크 내 백틱 깨짐 방지 및 분할 서식 보정
- **핵심 변경:** 4-백틱 중첩 펜스 `~~~` 정규화, 문장 중간 평문 3-백틱 무력화, 링크 라벨 내 백틱 제거, 분할 청크 `**` 굵은 글씨 균형 보정
- **주요 파일:** `src/bot/webhook.rs`, `src/bot/deliverables.rs`, `src/orchestrator/handoff.rs`

---

## 2026-12-22

### `[4abea2b]` feat(multi-agent): 콜사인/Reply 라우팅·Delta 핸드오프 원장·무음 로그 스레드·에이전트 레지스트리 구현
- **핵심 변경:** 중앙 `AgentId`/`AGENTS` 레지스트리, 문장 첫머리 콜사인(`agy`, `cdx`, `cdx!`) 및 답장(Reply) 자동 라우팅, 발화자 배지, 채널 공유 핸드오프 원장(`handoff_ledger`) 및 Delta 인계, 봇 앵커 기반 무음 로그 스레드 및 자동 보관 구현
- **주요 파일:** `src/adapters/registry.rs`, `src/orchestrator/handoff.rs`, `src/orchestrator/session.rs`, `src/bot/handler.rs`, `src/bot/commands/ask.rs`

### `[3dd3b77]` docs: CHANGE.md(15개 신규 커밋 반영) 및 README.md 최신 기능·운영 가이드 업데이트
- **핵심 변경:** 2026-12-17 ~ 2026-12-22 기간 커밋 이력 정리 및 README 최신화
- **주요 파일:** `CHANGE.md`, `README.md`

### `[61cda19]` fix(agy): 헤드리스 systemd 환경에서 SSH 통합 OAuth 토큰(-unified) 자동 감지 지원
- **핵심 변경:** 키링 미설치 헤드리스 Linux 서버에서 SSH `agy login` 시 생성되는 통합 OAuth 토큰 파일(`~/.gemini/antigravity-cli/antigravity-oauth-token-unified`)만 존재하는 경우, `agy` 자식 프로세스에 `SSH_CONNECTION`을 자동 주입해 인증 실패를 방지
- **주요 내용:** 토큰 파일 내용은 읽지 않고 존재 여부만 검사(`should_inject_headless_ssh_env`), 기존 기본 토큰(`antigravity-oauth-token`) 환경 및 SSH 셸 환경에는 영향 없음, 단위 테스트 추가 및 `README.md` 안내 보강
- **주요 파일:** `src/adapters/antigravity.rs`, `README.md`

---

## 2026-12-20

### `[52bff78]` feat(deliverables): 문단·코드블록 경계 자연 분할 개선 및 명령어·장문 마크다운 자동 파일 첨부 구현
- **핵심 변경:** 2,000자 초과 분할 시 문단·구분선·코드블록 논리 경계를 우선 적용하고 짧은 제목/라벨과 직후 코드블록·목록을 함께 유지(고아 헤더 방지)
- **산출물 자동 첨부:** `ENABLE_DELIVERABLE_ATTACHMENTS=true`일 때 실행 가능한 코드/명령어 블록(`.sh`, `.py`, `.rs`, `.sql`, `.yaml`, `.json`, `.toml`, `.env`, `.ini`, `.Dockerfile`, `.md`, `.js`, `.ts`, `.go`)을 노이즈 필터·중복 제거 후 추출하고, 1,900자 초과 응답은 전체 원문을 `orbital_response_YYYYMMDD_HHMMSS.md`로 함께 첨부
- **주요 파일:** `src/bot/deliverables.rs`, `src/bot/webhook.rs`, `src/bot/mod.rs`, `src/bot/handler.rs`, `src/bot/commands/ask.rs`

### `[172e28c]` fix(discord): 2,000자 초과 메시지 잘림 버그 수정 (UTF-8 안전 분할 및 코드블록 자동 닫기/재열기)
- **핵심 변경:** 웹훅 미설정 폴백 시 1,900자 이후 내용을 통째로 잘라 버리던 `.chars().take(1900)` 및 바이트 슬라이싱 기반 분할 로직을 제거하고, 공용 UTF-8 문자 수 기준 안전 분할기(`split_discord_message`, `send_channel_chunks`, `send_persona_or_channel`)로 전면 교체
- **개선 내용:** 코드블록 중간 분할 시 청크 끝 자동 닫기 및 다음 청크 동일 언어 재열기, 120ms 간격 순차 전송, 협업·병렬 커맨드 일반 채널 폴백 추가, 단위 테스트 4종 추가
- **주요 파일:** `src/bot/webhook.rs`, `src/bot/handler.rs`, `src/bot/commands/ask.rs`, `src/bot/commands/collaborate.rs`, `src/bot/commands/broadcast.rs`, `src/bot/commands/dispatch.rs`

### `[cced631]` feat(context): Discord 첨부 이미지·파일 자동 수신 및 최근 채널 대화 컨텍스트 주입 구현
- **핵심 변경:** 현재 메시지(최대 5건), 답장 대상 메시지(최대 3건), 직전 사용자 메시지(최대 3건)의 첨부 이미지·파일을 로컬(`ORBITAL_UPLOAD_DIR`, 기본 `/tmp/orbital/uploads`)에 자동 다운로드해 멀티모달 열람 경로를 주입하고, 최근 채널 히스토리(최대 10건·4,000자, 임베드 요약 및 시크릿 마스킹 적용)를 프롬프트에 자동 포함
- **안전 가드 및 연동:** 25MB 크기 제한, 파일명 경로 탐색 차단, attachment ID 중복 방지, 24시간 경과 파일 자동 정리, `/ask` 선택형 `attachment` 파라미터 추가, Git 자동 커밋에는 원본 프롬프트만 분리 전달
- **주요 파일:** `src/bot/context.rs`, `src/bot/mod.rs`, `src/bot/handler.rs`, `src/bot/commands/ask.rs`

### `[0ac79d2]` chore: 미사용 구형 세션 스크립트(__orbital_arch__.sh) 제거
- **핵심 변경:** 더 이상 사용하지 않는 이전 개발 환경 전용 세션 실행 스크립트 제거 (`__orbital__.sh`는 유지)
- **주요 파일:** `__orbital_arch__.sh`

### `[7029142]` refactor: Python 레거시 제거 및 Rust(orbital) 프로젝트를 저장소 루트로 통합
- **핵심 변경:** Python 레거시(`main.py`, `config.py`, `adapters/`, `bot/`, `orchestrator/`, `orbital-py/` 등)와 k3s·Helm·GitOps 파일(`charts/`, `docs/HOMELAB_GITOPS_GUIDE.md`, `DEPLOY_GUIDE.md`, `scripts/auto_rebuild_deploy.sh`)을 정리하고, `orbital-rs/` 핵심 파일(`Cargo.toml`, `Cargo.lock`, `build.rs`, `src/`, `Dockerfile`, `docker-compose.yaml`)을 저장소 루트로 승격 (`git mv`로 이력 보존)
- **호환 및 문서화:** `auto_updater.rs`가 루트 `Cargo.toml` 및 구형 `orbital-rs/Cargo.toml`을 모두 인식하도록 보정하고, `.dockerignore`, `.gitignore`, `.env.template`, `docker-compose.yaml`, `README.md`를 Rust 단독 루트 구조로 통합
- **주요 파일:** `Cargo.toml`, `Cargo.lock`, `build.rs`, `src/*`, `Dockerfile`, `docker-compose.yaml`, `.dockerignore`, `.gitignore`, `.env.template`, `README.md`

### `[8557b80]` feat(ux): AI 에이전트 작업 중 Discord 입력 중(Typing Indicator) 표시 추가
- **핵심 변경:** 일반 메시지(@멘션/Sticky), 이모지 리액션 협업, `/ask`, `/collaborate`, `/broadcast`, `/dispatch` 전 실행 경로에 Serenity 네이티브 `start_typing`을 적용하고 대화형 질문 UI 대기 전 즉시 해제
- **주요 파일:** `orbital-rs/src/bot/handler.rs`, `orbital-rs/src/bot/commands/ask.rs`, `orbital-rs/src/bot/commands/collaborate.rs`, `orbital-rs/src/bot/commands/broadcast.rs`, `orbital-rs/src/bot/commands/dispatch.rs`

### `[dd4cf11]` fix(routing): 비공개 카테고리 403 차단 버그 수정 (길드 채널 목록 조회 및 카테고리 ID 지원)
- **핵심 변경:** 비공개 카테고리에 대해 단건 채널 조회 API가 `403 Forbidden`을 반환하며 무응답 차단되던 버그를 길드 채널 목록 60초 캐시 조회(`fetch_guild_channel_map`)로 회피하고, `ORBITAL_ALLOWED_CATEGORIES`에 카테고리 이름과 숫자 ID 동시 매칭 및 오류 결과 미캐시 처리 적용
- **주요 파일:** `orbital-rs/src/bot/routing.rs`

### `[5cf9c89]` chore(env): orbital-rs 전용 .env.template 최신화 및 빈 환경변수 폴백·Dockerfile 빌드 보강
- **핵심 변경:** 미사용 Python 변수를 정리한 Rust 전용 `.env.template` 개편, `.gitignore` 변형 `.env.*` 차단 보강, `config.rs` 빈 환경변수 폴백(`non_empty_env`) 및 단위 테스트 추가, `Dockerfile`의 `COPY build.rs ./` 보강
- **주요 파일:** `.env.template`, `.gitignore`, `orbital-rs/.env.template`, `orbital-rs/Dockerfile`, `orbital-rs/src/config.rs`

### `[4435bc6]` feat(auto-updater): orbital-rs 내장 자동 업데이트 감지·빌드·유휴 재기동 기능 구현
- **핵심 변경:** systemd 단독 노드를 위한 내장 백그라운드 자동 업데이터 구현(`ORBITAL_AUTO_UPDATE=true` 시 활성)
- **안전 장치:** 비대화형 `git fetch`, 이력 분기·추적 파일 dirty 차단, `git pull --ff-only`, `nice -n 19` 저부하 릴리즈 빌드, `--version` 스모크 테스트, 원자적 교체 및 `.bak` 백업, `ActiveTaskTracker` 기반 유휴(Idle) 상태 확인 후 자가 재기동, `/status` 상태 표시 연동
- **주요 파일:** `orbital-rs/src/orchestrator/auto_updater.rs`, `orbital-rs/src/orchestrator/mod.rs`, `orbital-rs/src/config.rs`, `orbital-rs/src/main.rs`, `orbital-rs/src/bot/mod.rs`, `orbital-rs/src/bot/commands/status.rs`, `orbital-rs/src/bot/commands/collaborate.rs`, `orbital-rs/src/adapters/antigravity.rs`, `orbital-rs/src/adapters/codex.rs`, `.env.template`, `orbital-rs/README.md`

### `[af64f6b]` feat(version): orbital-rs 바이너리 버전 조회 명령어(--version/-V/version) 및 vYYYY.MM.DD-buildN 자동 버전 생성 추가
- **핵심 변경:** `build.rs`에서 최신 Git 커밋 날짜(KST) 및 당일 순번 기준 `vYYYY.MM.DD-buildN` 버전·커밋 해시·빌드 시각을 컴파일 타임 주입하고, 오프라인 CLI 인자(`--version`, `-V`, `version`, `--short-version`, `--help`) 및 Discord `/status` 출력 연동
- **주요 파일:** `orbital-rs/build.rs`, `orbital-rs/src/version.rs`, `orbital-rs/src/main.rs`, `orbital-rs/src/bot/commands/status.rs`

---

## 2026-12-18

### `[1bb9196]` fix(bot): 단일 봇 로그인 실패(401) 시 전체 컨테이너 크래시 및 discord 미임포트 버그 수정, 동적 봇 이름 별칭 지원
- **핵심 변경:** (구 Python 버전) `main.py`의 `import discord` 누락 수정, 단일 봇 `401 LoginFailure` 격리로 정상 봇 구동 유지, `self.user.name` 기반 동적 멘션 별칭 지원 *(이후 `7029142`에서 Python 레거시 정리됨)*
- **주요 파일:** `main.py`, `bot/discord_client.py`, `orbital-py/main.py`, `orbital-py/bot/discord_client.py`

---

## 2026-12-17

### `[566a6b1]` fix(orbital-rs): AGY 실행 실패 및 비정상 종료 stderr가 무음 처리되던 버그 수정
- **핵심 변경:** `agy` 바이너리 spawn 오류, 비정상 종료 코드(`stderr`), JSON `status: "ERROR"` 이벤트가 무시되지 않고 Discord 채널에 원인이 보고되도록 수정
- **주요 파일:** `orbital-rs/src/adapters/antigravity.rs`, `orbital-rs/src/bot/handler.rs`

### `[e9b4563]` feat(routing): orbital-rs에 카테고리/채널 격리 가드(ORBITAL_ALLOWED_CATEGORIES/CHANNELS) 구현
- **핵심 변경:** 다중 인스턴스 간 간섭을 막기 위해 `ORBITAL_ALLOWED_CATEGORIES` 및 `ORBITAL_ALLOWED_CHANNELS` 기반 `command_check`/이벤트 필터를 구현하고 미허용 채널에서 무응답 차단 처리
- **주요 파일:** `orbital-rs/src/bot/routing.rs`, `orbital-rs/src/bot/mod.rs`, `orbital-rs/src/bot/handler.rs`, `orbital-rs/src/config.rs`

### `[9b75fd5]` fix(session): /session attach 자동완성이 입력 중인 UUID를 기존 UUID로 덮어쓰는 버그 수정
- **핵심 변경:** `partial` 필터링, 사용자 입력값 최우선 노출, `~/.gemini/antigravity-cli/conversations/` 세션 탐색 보강
- **주요 파일:** `orbital-rs/src/bot/commands/session.rs`

---

## 2026-12-01

### `[eb25792]` feat(ui): Discord 대화형 질문 UI(버튼/드롭다운/직접입력 모달) 및 자동 세션 재개 구현
- **핵심 변경:** 비대화형 CLI(`agy -p`)의 `ask_question` 한계를 우회하기 위해 구조화된 `orbital-question` JSON 프로토콜을 도입하고, Antigravity·Codex 공통으로 동작하는 Discord 인터랙티브 UI를 Python/Rust 양측에 구현
- **UI 모드 지원:**
  - 단일 질문(4개 이하): 1-클릭 옵션 버튼(`(Recommended)` Primary 강조) + `✏️ 직접 입력` 모달 + `❌ 취소`
  - 단일 질문(복수 선택 또는 5개 이상): 드롭다운 셀렉트 메뉴 + 제출/직접입력/취소 버튼
  - 복수 질문(최대 4개): 질문별 드롭다운(선택 시 Embed 실시간 갱신) + 제출/직접입력/취소 버튼
  - 5분 타임아웃 시 컴포넌트 자동 비활성화 및 사용자 선택 시 동일 세션 자동 재개
- **스트리밍 마스킹:** 실시간 스트리밍 중 미완성 `orbital-question` 원시 JSON 노출 방지
- **테스트 검증:** Python 단위 테스트 25/25 통과, Rust `cargo test` 14/14 및 `cargo clippy` 경고 0건 통과
- **주요 파일:** `bot/interactive_question.py`, `bot/discord_client.py`, `bot/ui_streamer.py`, `orchestrator/session.py`, `orbital-py/*`, `orbital-rs/src/bot/question_ui.rs`, `orbital-rs/src/bot/commands/ask.rs`, `orbital-rs/src/bot/handler.rs`, `test_components.py`

---

## 2026-11-16

### `[2bb30f7]` feat(git): 자동 커밋 메시지에서 원본 프롬프트 제거 및 작업/사유 요약 포맷 적용
- **핵심 변경:** 자동 커밋 시 대용량 첨부파일 및 시스템 마커가 포함된 `User Prompt` 원문이 그대로 커밋 로그에 기록되던 문제를 개선
- **기능 구현:**
  - `extract_clean_request`: 첨부파일 블록, 시스템 마커, 코드 블록, 디스코드 멘션 및 접두사를 제거해 순수 요청 사유만 추출
  - `extract_work_summary`: 에이전트 응답에서 핵심 작업 불릿/요약 최대 3개 자동 추출
  - 커밋 본문 표준화(`• 작업 요약`, `• 작업 사유`, `Changed Files`, `Executed by Agent`)
  - Python(`orbital-py`, 루트) 및 Rust(`orbital-rs/src/orchestrator/git_manager.rs`) 양측 동기화
- **주요 파일:** `orchestrator/git_manager.py`, `orchestrator/dispatcher.py`, `orbital-py/orchestrator/*`, `orbital-rs/src/orchestrator/git_manager.rs`, `orbital-rs/src/bot/commands/ask.rs`, `orbital-rs/src/bot/handler.rs`, `test_components.py`

---

## 2026-11-14

### `[9e0acc0]` fix(safety_guard): Python 보안 가드레일 첨부파일/코드 블록 제외 및 `shutdown`/`reboot` 정규식 정밀화
- **핵심 변경:** 첨부 로그 파일(`message.txt`) 내 `INFO - Shutdown complete` 등 무해한 문자열이 시스템 셧다운 명령으로 오탐되어 작업이 차단되는 문제 해결
- **개선 내용:** 첨부파일 블록 및 마크다운 코드 블록을 검사 대상에서 제외하고, 실제 쉘 CLI 구문(`shutdown -h now`, `systemctl poweroff` 등)만 정밀 차단
- **주요 파일:** `orchestrator/safety_guard.py`, `orbital-py/orchestrator/safety_guard.py`

### `[f68ffdf]` fix(safety_guard): Rust(`orbital-rs`) 보안 가드레일 `shutdown`/`reboot` 오탐 방지 패치
- **핵심 변경:** `orbital-rs`의 `SafetyGuard`에 첨부파일/코드 블록 제외 및 정밀 명령어 정규식 패턴 적용, 단위 테스트 추가
- **주요 파일:** `orbital-rs/src/orchestrator/safety_guard.rs`

---

## 2026-11-13

### `[3fa9436]` fix(orbital-rs): 스레드 상세 작업 이력 복원 및 완료 시 자동 보관(Archive) 적용
- **핵심 변경:** Rust 버전에서 스레드에 도구 호출·추론·사용량 로그가 표시되지 않고 스레드가 사이드바에 누적되던 문제 해결
- **개선 내용:**
  - Antigravity/Codex 어댑터에서 Tool 실행/완료, Thinking 토큰, 실시간 토큰 사용량 파싱 및 스레드 중계 복원
  - 작업 완료 즉시 스레드 자동 보관(`archived(true)`) 처리하여 좌측 사이드바 난립 방지
- **주요 파일:** `orbital-rs/src/adapters/antigravity.rs`, `orbital-rs/src/adapters/codex.rs`, `orbital-rs/src/adapters/models.rs`, `orbital-rs/src/bot/commands/ask.rs`, `orbital-rs/src/bot/handler.rs`

### `[53f76ed]` feat(bot): 디스코드 스레드 상세 로그 스트리밍 및 `/session sticky` 상시 감시 모드 구현
- **핵심 변경:** Rust 봇에 작업 로그용 스레드 생성 스트리밍 및 채널 상시 감시(Sticky) 모드 구현
- **주요 파일:** `orbital-rs/src/bot/commands/ask.rs`, `orbital-rs/src/bot/commands/session.rs`, `orbital-rs/src/bot/handler.rs`, `orbital-rs/src/orchestrator/session.rs`

### `[34379e1]` feat(bot): `agent` 옵션에 `agy` 약어 검색 및 선택 지원
- **핵심 변경:** 슬래시 커맨드 `agent` 선택 파라미터에 `agy` 약어 표기 추가
- **주요 파일:** `orbital-rs/src/bot/commands/session.rs`

### `[a54c60e]` fix(bot): 슬래시 커맨드 등록 실패 시 봇 프로세스 크래시 방지 및 예외 처리
- **핵심 변경:** Guild/Global 슬래시 커맨드 등록 오류 발생 시 치명적 종료 대신 경고 로그 후 봇 구동 유지
- **주요 파일:** `orbital-rs/src/bot/mod.rs`

### `[bd57e20]` feat(bot): `DISCORD_GUILD_ID` 환경변수를 통한 서버 전용 슬래시 커맨드 즉시 등록 지원
- **핵심 변경:** 전역 등록 대기(최대 1시간) 없이 지정 길드에 0초 즉시 커맨드 등록 기능 추가
- **주요 파일:** `orbital-rs/src/bot/mod.rs`

### `[51e9cd5]` docs(orbital-rs): Standalone(비컨테이너/systemd) 환경 구동 가이드 보강
- **핵심 변경:** Docker/K3s 외 리눅스 호스트 단독 빌드 및 systemd 서비스 구동 절차 문서화
- **주요 파일:** `orbital-rs/README.md`

---

## 2026-11-12

### `[6e27ef3]` chore(structure): 최상위 저장소를 `orbital-py` / `orbital-rs` 듀얼 트랙 구조로 정비
- **핵심 변경:** 기존 Python 엔진을 `orbital-py/` 하위 트리로 구성하고 최상위 `README.md`에 듀얼 아키텍처 안내 반영
- **주요 파일:** `orbital-py/*` (28개 파일), `README.md`

### `[796f743]` refactor(orbital-rs): Rust 코드베이스를 `orbital-rs/` 디렉토리로 경로 분리
- **핵심 변경:** 기존 Python 운영 환경과의 충돌을 막기 위해 Rust 소스(`Cargo.toml`, `src/`, `Dockerfile`, `docker-compose.yaml`)를 `orbital-rs/`로 분리
- **주요 파일:** `orbital-rs/*`, `Dockerfile`, `.gitignore`

### `[33c2690]` feat(orbital-rs): Rust 기반 Orbital Core v2 리메이크 구현 개시
- **핵심 변경:** Serenity + Poise + Tokio 기반 고성능 Rust 오케스트레이터 핵심 프레임워크 구현
- **포함 기능:** Antigravity/Codex 비동기 스트리밍 어댑터, 슬래시 커맨드(`/ask`, `/session`, `/collaborate`, `/broadcast`, `/dispatch`, `/status`), Webhook 페르소나 전송, `SafetyGuard`, `SessionManager`, 이모지 리액션 핸들러
- **주요 파일:** `Cargo.toml`, `src/*`, `Dockerfile`, `charts/*`, `AGENTS.md`

### `[3c95b2b]` docs(agents): `AGENTS.md` 다중 에이전트 페르소나 및 협업 지침 고도화
- **핵심 변경:** Discord 마크다운 규칙, Antigravity/Codex 협업 원칙, 산출물 자동 첨부 및 보안 수칙 구체화
- **주요 파일:** `AGENTS.md`

### `[43d7b8c]` chore(docker): 로컬 호스트 root 환경 및 통합 세션 마운트용 `docker-compose.yaml` 구성
- **핵심 변경:** `/workspace`, `/usr/local/bin/agy`, `/root/.gemini`, `/root/.codex`, `/root/.gitconfig` 볼륨 마운트 및 호스트 네트워크 설정
- **주요 파일:** `docker-compose.yaml`

---

## 2026-11-11

### `[e0326e8]` chore: 세션 테스트 스크립트 정리 (`__orbital__.sh` 수정)
- **주요 파일:** `__orbital__.sh`

### `[daddbe5]` fix: `__orbital__.sh` 세션 스크립트 복구 및 아키텍처 세션 스크립트(`__orbital_arch__.sh`) 추가
- **주요 파일:** `__orbital__.sh`, `__orbital_arch__.sh`

### `[9e5b76d]` chore(helm): `charts/values.yaml` 설정 원복 (오주문 롤백)
- **주요 파일:** `charts/values.yaml`

### `[cee5417]` fix(helm): 파드 OOM 방지를 위한 메모리 리소스 상향 조정
- **주요 파일:** `charts/values.yaml`

### `[6b11634]` chore(helm): 파드 재배포용 Helm values 이미지/설정 갱신
- **주요 파일:** `charts/values.yaml`

### `[7c57a20]` fix(session): 세션 상태 영구 볼륨 저장 및 작업 디렉토리 변경(`!cd`) 시 활성 세션 유지
- **핵심 변경:** `.orbital_sessions.json`을 영구 마운트 경로에 보존하고, 작업 경로 전환 시 기존 에이전트 대화 세션 ID가 초기화되지 않도록 승계 유지 로직 적용
- **주요 파일:** `orchestrator/session.py`, `bot/discord_client.py`, `test_components.py`

---

## 2026-11-09

### `[2d07bf6]` feat(helm): 허용 카테고리를 홈랩 전용으로 갱신 및 `/workspace` 경로 표준화
- **주요 파일:** `charts/values.yaml`, `charts/templates/deployment.yaml`

### `[91f2049]` fix(scripts): 자동 리빌드 배포 스크립트 프로젝트 경로 수정
- **주요 파일:** `scripts/auto_rebuild_deploy.sh`

### `[d92b98a]` fix(helm): 동적 환경변수 주입, `hostPath /workspace` 및 `nodeSelector` 적용
- **주요 파일:** `charts/templates/deployment.yaml`, `charts/values.yaml`

---

## 2026-11-08

### `[1f4d2e1]` docs: Homelab GitOps 아키텍처 및 배포 가이드 문서 추가
- **주요 파일:** `docs/*`, `README.md`

### `[7a75e08]` docs: Argo CD GitOps 파이프라인 운영 가이드(`DEPLOY_GUIDE.md`) 추가
- **주요 파일:** `DEPLOY_GUIDE.md`

### `[a1fb488]` feat(k8s): `agy` 바이너리, Gemini 인증(`.gemini`), 작업공간(`/workspace`) 볼륨 마운트 추가
- **주요 파일:** `charts/templates/deployment.yaml`, `charts/values.yaml`

### `[330fa45]` feat(gitops): Argo CD GitOps용 Helm 차트 및 자동 빌드/배포 스크립트 추가
- **주요 파일:** `charts/Chart.yaml`, `charts/values.yaml`, `charts/templates/*`, `scripts/auto_rebuild_deploy.sh`

---

## 2026-11-04

### `[b45ed54]` refactor(config): 환경변수 템플릿을 `.env.template`으로 표준화 및 `.env.example` 제거
- **주요 파일:** `.env.template`, `.env.example`, `README.md`

### `[5a76af7]` test: 단위 테스트 설정을 로컬 `.env` 설정으로부터 격리
- **주요 파일:** `test_components.py`

### `[686217e]` docs: 다중 인스턴스 및 카테고리 라우팅 가이드가 포함된 `.env.template` 추가
- **주요 파일:** `.env.template`

---

## 2026-11-03

### `[1c254ed]` feat(routing): 카테고리 기반 자동 인스턴스 매핑 및 라우팅(`ORBITAL_ALLOWED_CATEGORIES`) 구현
- **핵심 변경:** Discord 카테고리 이름에 따라 회사/홈랩 등 다중 Orbital 인스턴스가 담당 채널 및 하위 스레드 이벤트를 자동 분리 처리하도록 구현
- **주요 파일:** `bot/discord_client.py`, `config.py`, `main.py`, `test_components.py`

### `[74462c5]` chore: 저장소 최초 라이선스(`LICENSE`) 커밋
- **주요 파일:** `LICENSE`

---

## 2026-11-02

### `[43cf822]` feat(routing): 다중 인스턴스(회사/홈랩) 이벤트 라우팅 가드절 및 충돌 방지 로직 구현
- **핵심 변경:** `ORBITAL_ALLOWED_CHANNELS`, `ORBITAL_PREFIX`, `ORBITAL_ENV` 배지/푸터 및 Presence 충돌 방지 로직 도입
- **주요 파일:** `bot/discord_client.py`, `bot/ui_streamer.py`, `config.py`, `main.py`, `test_components.py`

---

## 2026-10-28

### `[d9c0409]` feat(security): 사내 무단 포트 스캔 금지 정책 추가 및 보안관리자 알림 가드레일 구현
- **핵심 변경:** `nmap`, `masscan`, `nc -z`, `rustscan`, `zmap` 및 소켓 스위프 시도를 감지·차단하고 감사 로그 및 관리자 알림을 발송하는 가드레일 추가
- **주요 파일:** `orchestrator/safety_guard.py`, `AGENTS.md`, `test_components.py`

### `[4d24279]` fix(workspace): 작업 디렉토리 변경 시 세션 격리 및 자연어 `cd` 자동 인식 지원
- **핵심 변경:** 작업 디렉토리 변경 시 프롬프트에 대상 경로를 강제 주입하고, 자연어 경로 이동 지시를 자동 감지하도록 개선
- **주요 파일:** `orchestrator/session.py`, `bot/discord_client.py`, `test_components.py`

---

## 2026-10-26

### `[f035e3b]` feat(quota): Gemini 주력 모델 실시간 쿼터 최우선 표출 및 서드파티 모델 분리
- **핵심 변경:** `!usage` / 쿼터 출력 시 주력 모델(Gemini)을 최상단에 배치하고 서드파티 모델을 구분 표시
- **주요 파일:** `orchestrator/usage_tracker.py`, `test_components.py`

---

## 2026-10-16

### `[b4d65d2]` fix(reaction): 에이전트당 호출 이모지를 1개로 단일화 (Antigravity: `🅰️`, Codex: `🇨`)
- **주요 파일:** `bot/discord_client.py`, `test_components.py`

### `[7000454]` feat(reaction): Codex 호출 이모지를 `🇨`로 변경 및 범용 이모지(`🤖`/`💻`) 제외
- **주요 파일:** `bot/discord_client.py`, `test_components.py`

### `[e8c5398]` feat(reaction): 봇 및 타인 메시지에 이모지 반응/답장 추가 시 에이전트 추론 실행 지원
- **주요 파일:** `bot/discord_client.py`, `test_components.py`

### `[f583037]` fix(relay,codex): 멘션 릴레이 파서 고도화 및 Codex 세션 중복 실행(`active writer`) 충돌 방지
- **핵심 변경:** 릴레이 멘션 정규식 고도화(코드 블록 무시, 한국어 조사/볼드 대응) 및 Codex `active writer` 충돌 시 자동 대기·재시도 로직 추가
- **주요 파일:** `adapters/codex.py`, `orchestrator/dispatcher.py`, `bot/discord_client.py`, `test_components.py`

---

## 2026-10-07

### `[d7fc54f]` feat(security): `SecretMasker` PII·고객사 키워드 필터링 강화 및 동적 `!mask` 커맨드 구현
- **핵심 변경:** API 키/토큰 외 개인정보(PII) 및 사용자 정의 키워드 실시간 마스킹, 채널별 `!mask` 동적 제어 커맨드 추가
- **주요 파일:** `bot/secret_masker.py`, `bot/discord_client.py`, `bot/ui_streamer.py`, `config.py`, `test_components.py`

---

## 2026-10-06

### `[4816881]` feat(usage): 실시간 Codex Rate Limit, ChatGPT 쿼터 및 예상 비용 추적 구현
- **주요 파일:** `adapters/codex.py`, `orchestrator/usage_tracker.py`, `test_components.py`

---

## 2026-10-02

### `[877002a]` fix(resilience): 장애 허용 가드레일 및 세션 락 자동 복구(Auto-Lock Recovery) 구현
- **핵심 변경:** `on_message`, `on_error`, `execute_and_stream` 예외 격리 및 비정상 중단 시 채널 세션 락 자동 해제·복구 로직 도입
- **주요 파일:** `bot/discord_client.py`, `bot/ui_streamer.py`, `main.py`, `orchestrator/dispatcher.py`, `orchestrator/usage_tracker.py`, `test_components.py`

### `[47fc755]` fix(usage): Discord 2,000자 제한 대응 및 Codex 채널 라우팅 개선
- **주요 파일:** `bot/discord_client.py`, `orchestrator/usage_tracker.py`

### `[5f90668]` feat(quota): 실시간 모델 쿼터(5시간/주간 한도) API 연동
- **주요 파일:** `orchestrator/usage_tracker.py`, `bot/discord_client.py`

### `[c2c44f1]` feat(usage): `!usage` 명령어를 실시간 턴별 토큰 추적 중심으로 개선
- **주요 파일:** `orchestrator/usage_tracker.py`, `orchestrator/dispatcher.py`, `orchestrator/session.py`, `bot/discord_client.py`, `test_components.py`

### `[02de94c]` fix(git): Git 관리를 Orbital 디렉토리로 격리하고 공유 루트 자동 `git init` 차단
- **주요 파일:** `orchestrator/git_manager.py`, `config.py`, `.env.example`, `test_components.py`

### `[dc4ff74]` feat: Orbital 독립 Git 저장소 초기 구축 (Python v1 코어 전체 구현)
- **핵심 변경:** 다중 에이전트(Antigravity, Codex, Claude, OpenCode) CLI 어댑터, Discord 봇 클라이언트, 마크다운 안전 분할 스트리머, 첨부파일/산출물 자동 변환 핸들러, 세션 버스, Git 자동 커밋, 보안 가드레일, 시크릿 마스커, 사용량 추적기 및 초기 단위 테스트 스위트 구축
- **주요 파일:** `main.py`, `config.py`, `adapters/*`, `bot/*`, `orchestrator/*`, `Dockerfile`, `docker-compose.yaml`, `AGENTS.md`, `README.md`, `test_components.py`
