# ==========================================
# Orbital Core v2 (Rust) - Multi-Agent Dockerfile
# Ultra-fast, single binary async orchestrator
# ==========================================

# ------------------------------------------
# Stage 1: Build the Rust binary
# ------------------------------------------
FROM rust:bookworm AS builder

WORKDIR /usr/src/orbital

# 1. 의존성 캐싱 레이어
COPY Cargo.toml Cargo.lock* ./
RUN mkdir src && echo "fn main() {}" > src/main.rs
RUN cargo build --release || true
RUN rm -rf src

# 2. 실제 소스코드 및 빌드 스크립트 복사 후 최종 릴리즈 빌드
COPY build.rs ./
COPY src src
RUN touch src/main.rs && cargo build --release

# ------------------------------------------
# Stage 2: Runtime environment
# ------------------------------------------
FROM debian:bookworm-slim AS runtime

ENV DEBIAN_FRONTEND=noninteractive \
    DEFAULT_WORKSPACE=/workspace \
    AGY_PATH=/usr/local/bin/agy \
    CODEX_PATH=/usr/bin/codex \
    TZ=Asia/Seoul \
    HOME=/root

# 1. 필수 런타임 시스템 패키지 및 Node.js (Codex CLI용)
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    curl \
    git \
    bash \
    procps \
    gnupg \
    && mkdir -p /etc/apt/keyrings \
    && curl -fsSL https://deb.nodesource.com/gpgkey/nodesource-repo.gpg.key | gpg --dearmor -o /etc/apt/keyrings/nodesource.gpg \
    && echo "deb [signed-by=/etc/apt/keyrings/nodesource.gpg] https://deb.nodesource.com/node_20.x nodistro main" > /etc/apt/sources.list.d/nodesource.list \
    && apt-get update \
    && apt-get install -y nodejs \
    && npm install -g @openai/codex \
    && apt-get clean \
    && rm -rf /var/lib/apt/lists/*

# 2. 호스트 마운트 포인트 생성
RUN mkdir -p /workspace /root/.gemini /root/.codex /app

# 3. 1단계에서 빌드된 Rust 바이너리 배치
COPY --from=builder /usr/src/orbital/target/release/orbital /usr/local/bin/orbital

WORKDIR /workspace

# 4. 엔트리포인트 실행
CMD ["/usr/local/bin/orbital"]
