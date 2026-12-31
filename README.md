![Orbital Core v2](assets/orbital-banner.png)

# Orbital Core v2 (Rust Engine)

고성능 비동기 Rust 기반 멀티 에이전트(**Antigravity · Codex · OpenCode**) Discord 오케스트레이터입니다.

> 📋 **[변경 이력 (CHANGE.md)](CHANGE.md)** · ⚙️ **[환경변수 템플릿 (.env.template)](.env.template)** · 🤖 **[에이전트 지침 (AGENTS.md)](AGENTS.md)**

## 주요 특징

### 멀티 에이전트 & 협업
- **3-에이전트 통합 런타임:** `tokio` + `serenity` + `poise` 단일 바이너리 기반, **Antigravity(🪐)** · **Codex(⚡)** · **OpenCode(🌊)** 공통 규격 연동 (향후 Claude 확장 슬롯 준비)
- **전 에이전트 공통 `*_PATH` / `*_MODEL` 규격:** `AGY_PATH`/`AGY_MODEL`, `CODEX_PATH`/`CODEX_MODEL`, `OPENCODE_PATH`/`OPENCODE_MODEL` 대칭 지원 및 채널별 `/session model` 오버라이드
- **스마트 입력 라우팅:** 문장 첫머리 단축 콜사인(`agy`, `cdx`, `oc`, `!` 접미사로 Sticky 즉시 전환), Discord **Reply(답장)** 자동 라우팅, 이모지 리액션(🪐 / ⚡ / 🌊 / 🤝), 응답 상단 발화자 배지
- **공유 핸드오프 원장(Delta 기억):** 채널별 `handoff_ledger`에 결론·실제 변경 파일·커밋 SHA를 기록하고, 에이전트 전환 시에만 미열람 변경분을 자동 주입
- **채널 단위 작업 직렬화 락:** `ChannelExecutionGate`로 동일 채널 내 동시 파일 수정 충돌(`.git/index.lock` 등) 방지, 타 채널은 병렬 실행

### Discord UX & 출력 안정성
- **무음 로그 스레드:** 봇 메시지 기준 스레드 생성 + `SUPPRESS_NOTIFICATIONS` 무음 로그 + 완료 시 자동 보관으로 알림 공해 차단
- **대화형 질문 UI:** `orbital-question` JSON 프로토콜 기반 버튼/드롭다운 응답 및 세션 자동 재개 (질문 대기 진입 전 채널 락 자동 해제)
- **입력 중(Typing Indicator) 표시:** AI 작업 진행 중 Discord 입력창 상단에 실시간 표시
- **첨부 이미지·파일 수신 & 대화 컨텍스트 주입:** 현재/답장/직전 메시지의 이미지·파일 자동 저장(`ORBITAL_UPLOAD_DIR`, 기본 `/tmp/orbital/uploads`, 25MB/24시간 자동 정리) 및 최근 채널 히스토리(최대 10건, 시크릿 마스킹) 자동 주입
- **Discord 마크다운 정규화 & 안전 분할:** 공통 `FenceTracker`로 3-백틱/4-백틱 중첩 마크다운·평문 백틱·링크 내 백틱 깨짐 방지, UTF-8 안전 분할 및 코드펜스/굵은 글씨 자동 균형 보정
- **산출물 자동 파일 내보내기:** `ENABLE_DELIVERABLE_ATTACHMENTS=true`일 때 실행 가능 코드·명령어 블록(`.sh`, `.py`, `.rs`, `.sql`, `.yaml`, `.json`, `.toml`, `.env`, `.ini`, `.Dockerfile`, `.md`, `.js`, `.ts`, `.go`) 및 EOF 미닫힘 블록 보존, 1,900자 초과 시 전체 원문(`.md`) 첨부

### 운영 & 자동화
- **사용자·역할 화이트리스트 접근 제어:** `ORBITAL_ALLOWED_USERS` / `ORBITAL_ALLOWED_ROLES` 숫자 ID 기반 인가(미설정 시 전체 허용) — 슬래시/자동완성/질문 UI 버튼은 본인만 보이는 비공개(Ephemeral) 차단, 일반 채팅·리액션은 조용히 무시
- **다중 인스턴스 카테고리 격리:** 길드 채널 목록 60초 캐시 조회(비공개 카테고리 `403` 회피) 및 `ORBITAL_ALLOWED_CATEGORIES`(이름 또는 숫자 ID) / `ORBITAL_ALLOWED_CHANNELS` 지원
- **내장 자동 업데이터 & 버전 조회:** 원격 변경 감지 → `git pull --ff-only` → `cargo build --release` → `--version` 검증 → 유휴(Idle) 안전 재기동 (`vYYYY.MM.DD-buildN`)
- **헤드리스 Linux OAuth 보정:** 키링 미설치 환경의 `antigravity-oauth-token-unified` 자동 감지 및 `SSH_CONNECTION` 보정

## 슬래시 커맨드 요약

| 커맨드 | 주요 옵션 | 설명 |
| --- | --- | --- |
| `/session list` | — | 현재 채널 바인딩 세션, 에이전트별 모델 프로필(적용 출처 표시), 공유 원장 요약 및 동기화 시점 조회 |
| `/session attach` / `detach` / `new` / `sticky` | `agent`, `session_id`, `enabled` | Antigravity·Codex·OpenCode 세션 바인딩 및 상시 감시 설정 (Antigravity/OpenCode 세션 ID 자동완성 지원) |
| `/session model` | `agent`, `model` | 채널별 에이전트 모델 지정/초기화 (자동완성 지원, `default`/`reset`/`none` 또는 생략 시 `.env`/CLI 기본값 복귀) |
| `/session ledger` | `limit`, `clear` | 공유 핸드오프 원장 최근 항목 조회 및 초기화 (`clear: true`) |
| `/ask` | `agent`, `prompt`, `attachment` | 지정 에이전트(`Antigravity` / `Codex` / `OpenCode`) 질의 및 첨부 파일 분석 |
| `/collaborate` | `prompt`, `mode`, `first_agent`, `second_agent` | 2턴 협업(`PeerReview` / `Debate` / `Relay`), 세션·원장·산출물·자동 커밋 통합 |
| `/broadcast` | `prompt`, `include_opencode` | 동일 질문을 복수 에이전트에 읽기 전용 병렬 전송 |
| `/dispatch` | `antigravity_task`, `codex_task`, `opencode_task` | 에이전트별 역할을 파일 충돌 방지용 순차 직렬 실행으로 발주 |
| `/status` | — | 빌드 버전, 실행 환경, 자동 업데이트 상태, 3종 CLI 경로/기본 모델, 채널 락/대기열, 원장 건수 헬스 체크 |

## 멀티 에이전트 입력 단축법

| 방식 | 예시 | 동작 |
| --- | --- | --- |
| **1턴 콜사인** | `agy 설계 점검해줘`, `cdx 단위 테스트 짜줘`, `oc 로그 요약해줘` | 문장 첫머리 지정으로 해당 턴만 지정 에이전트 호출 |
| **Sticky 전환** | `cdx!`, `agy! 설계부터 다시 보자`, `oc!` | 채널의 기본 응답 에이전트를 즉시 변경 |
| **답장(Reply) 라우팅** | 특정 에이전트 말풍선에 Discord 답장 | 콜사인 없이 동일 에이전트가 이어서 응답 |
| **이모지 리액션** | 🪐 / ⚡ / 🌊 / 🤝 | 메시지에 리액션 추가 시 즉시 실행 (🪐 Antigravity, ⚡ Codex, 🌊 OpenCode, 🤝 협업) |

## 멀티 에이전트 환경변수 설정 (`*_PATH` / `*_MODEL`)

모든 에이전트가 동일한 환경변수 규격을 따르며, systemd 최소 `PATH` 환경을 고려해 `*_PATH`는 절대경로 지정을 권장합니다.

```env
# 모델 적용 우선순위: 채널별 /session model > 아래 *_MODEL 환경변수 > 각 CLI 자체 기본 설정
AGY_PATH=/usr/local/bin/agy
# AGY_MODEL=

CODEX_PATH=/usr/bin/codex
# CODEX_MODEL=

OPENCODE_PATH=/usr/local/bin/opencode
# OPENCODE_MODEL=opencode/big-pickle
```

## 빠른 시작 (빌드 및 버전 확인)

```bash
cp .env.template .env
# .env 파일에 DISCORD_TOKEN 및 환경별 값을 입력합니다.

cargo test
cargo build --release

# 오프라인 버전 조회
./target/release/orbital --version
./target/release/orbital --short-version
```

## systemd 데몬 등록 (운영 권장)

환경 권한에 따라 **시스템 서비스(`systemctl`)** 또는 **사용자 서비스(`systemctl --user`)** 중 하나를 선택해 등록합니다.

### 방식 1: 시스템 서비스 (`systemctl` — root / 서버 공용)

`/etc/systemd/system/orbital.service`:

```ini
[Unit]
Description=Orbital Core v2 (Rust) Discord Orchestrator
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=root
WorkingDirectory=/workspace/discord-bot-orbital
Environment=HOME=/root
Environment=TZ=Asia/Seoul
EnvironmentFile=/workspace/discord-bot-orbital/.env
ExecStart=/workspace/discord-bot-orbital/target/release/orbital
Restart=always
RestartSec=5
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=multi-user.target
```

서비스 활성화 및 확인:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now orbital
sudo systemctl status orbital --no-pager
sudo journalctl -u orbital -f
```

### 방식 2: 사용자 서비스 (`systemctl --user` — 비-root 개발 서버 권장)

`~/.config/systemd/user/orbital.service` (시스템 서비스와 달리 `User=` 항목을 생략하고 `WantedBy=default.target`을 사용합니다):

```ini
[Unit]
Description=Orbital Core v2 (Rust) Discord Orchestrator (User Service)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=%h/workspace/discord-bot-orbital
Environment=TZ=Asia/Seoul
Environment=PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin:/bin
EnvironmentFile=%h/workspace/discord-bot-orbital/.env
ExecStart=%h/workspace/discord-bot-orbital/target/release/orbital
Restart=always
RestartSec=5
StandardOutput=journal
StandardError=journal

[Install]
WantedBy=default.target
```

서비스 활성화, SSH 로그아웃 후 상시 유지(`linger`) 설정 및 확인:

```bash
mkdir -p ~/.config/systemd/user

# SSH 로그아웃 이후에도 사용자 서비스가 종료되지 않도록 유지 (최초 1회, sudo 권한 필요 시 관리자 실행)
sudo loginctl enable-linger "$USER"

systemctl --user daemon-reload
systemctl --user enable --now orbital
systemctl --user status orbital --no-pager
journalctl --user -u orbital -f
```

> **참고:** 실제 저장소 위치가 `~/workspace/discord-bot-orbital`과 다르면 유닛 파일의 `%h/workspace/discord-bot-orbital` 경로를 환경에 맞게 수정하세요.

> **헤드리스 Linux(키링 미설치) 참고:** SSH 셸에서 `agy login`을 수행해 `~/.gemini/antigravity-cli/antigravity-oauth-token-unified`만 생성된 경우, `orbital`이 실행 시 이를 자동 감지해 `agy` 자식 프로세스에 `SSH_CONNECTION`을 보정합니다. 따라서 systemd 유닛에 `SSH_CONNECTION`을 수동 추가하지 않아도 됩니다.

## 내장 자동 업데이터 설정 (systemd 전용)

개발 기준 호스트에서는 `ORBITAL_AUTO_UPDATE=false`로 두고, 원격 운영 노드(`dev-svr`, `PVE` 등)에서 `true`로 활성화하는 구성을 권장합니다.

```env
ORBITAL_AUTO_UPDATE=true
ORBITAL_AUTO_UPDATE_INTERVAL_SECS=300
ORBITAL_AUTO_UPDATE_REMOTE=origin
ORBITAL_AUTO_UPDATE_BRANCH=main
ORBITAL_AUTO_UPDATE_BUILD_JOBS=2
ORBITAL_AUTO_UPDATE_NOTIFY=true
# Restart=always 노드는 0, Restart=on-failure 노드는 1 지정
ORBITAL_AUTO_UPDATE_EXIT_CODE=0

# Private GitHub 저장소용 읽기 전용 Deploy Key (선택)
GIT_SSH_COMMAND="ssh -i /path/to/id_ed25519_orbital -o IdentitiesOnly=yes -o BatchMode=yes"
```

별도 Deploy Key를 사용할 때 일반 터미널에서도 `git pull`이 동작하도록 저장소별로 1회 설정할 수 있습니다:

```bash
git config core.sshCommand "ssh -i /path/to/id_ed25519_orbital -o IdentitiesOnly=yes"
```

## Docker 구동 (선택)

```bash
docker compose up -d --build
docker logs -f orbital-orchestrator
```

Docker 환경에서는 충돌 방지를 위해 `ORBITAL_AUTO_UPDATE=false`를 유지하세요.

## 프로젝트 구조

- `assets/orbital-banner.png`: README 상단 배너 이미지
- `Cargo.toml`, `Cargo.lock`, `build.rs`: 패키지 및 빌드 버전 자동 주입 설정
- `src/main.rs`, `src/config.rs`, `src/version.rs`: 엔트리포인트, 전 에이전트 `*_PATH`/`*_MODEL` 설정, 버전 조회
- `src/adapters/`
  - `antigravity.rs`: Antigravity CLI 어댑터 (헤드리스 통합 토큰 보정 포함)
  - `codex.rs`: Codex CLI 어댑터
  - `opencode.rs`: OpenCode CLI JSONL 스트리밍 어댑터
  - `registry.rs`: 콜사인·Reply·이모지 중앙 레지스트리
- `src/bot/`
  - `handler.rs`, `runner.rs`: Discord 이벤트 핸들러 및 공통 턴 실행·락·무음 스레드·원장 헬퍼
  - `commands/`: 슬래시 커맨드 (`session`, `ask`, `collaborate`, `broadcast`, `dispatch`, `status`)
  - `routing.rs`, `question_ui.rs`, `context.rs`, `deliverables.rs`, `webhook.rs`: 라우팅 격리, 대화형 질문 UI, 첨부/컨텍스트 주입, 산출물 첨부, `FenceTracker`·UTF-8 안전 분할
- `src/orchestrator/`
  - `session.rs`: 세션·모델 프로필·원장 저장
  - `handoff.rs`: Delta 핸드오프 원장 포맷팅
  - `channel_lock.rs`: 채널 단위 작업 직렬화 게이트
  - `safety_guard.rs`, `git_manager.rs`, `auto_updater.rs`: 보안 가드, Git 자동 커밋, 내장 자동 업데이터
- `.env.template`: 환경변수 표준 템플릿
- `AGENTS.md`: 공통 에이전트 협업 가이드라인
- `CHANGE.md`: 변경 이력

## 테스트

단위 테스트(총 73종)는 아래 명령으로 실행합니다:

```bash
cargo test
```
