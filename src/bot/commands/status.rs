use crate::bot::{Context, Error};
use crate::version;
use std::path::Path;

fn format_cli_status(path: &Path, default_model: Option<&str>, missing_label: &str) -> String {
    if path.is_file() {
        match default_model {
            Some(m) => format!("✅ 바이너리 확인 (기본 모델: {})", m),
            None => "✅ 바이너리 확인 (기본 모델: CLI 자체 설정)".to_string(),
        }
    } else {
        missing_label.to_string()
    }
}

/// 호스트 마운트 상태, 바이너리 경로, 세션/원장/동시성 헬스 체크를 조회합니다.
#[poise::command(slash_command)]
pub async fn status(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer().await?;

    let cfg = &ctx.data().config;
    let channel_id = ctx.channel_id().get();
    let session_mgr = &ctx.data().session_mgr;
    let channel_data = session_mgr.get_channel_session(channel_id).await;

    let ws_ok = if cfg.default_workspace.is_dir() {
        "✅ 마운트 정상"
    } else {
        "❌ 디렉토리 없음"
    };
    let agy_ok = format_cli_status(
        &cfg.agy_path,
        cfg.agy_default_model.as_deref(),
        "⚠️ 바이너리 미발견",
    );
    let cdx_ok = format_cli_status(
        &cfg.codex_path,
        cfg.codex_default_model.as_deref(),
        "ℹ️ 연동 대기",
    );
    let oc_ok = format_cli_status(
        &cfg.opencode_path,
        cfg.opencode_default_model.as_deref(),
        "ℹ️ 연동 대기",
    );
    let gemini_ok = if cfg.gemini_dir.is_dir() {
        "✅ 세션 마운트 정상"
    } else {
        "⚠️ 세션 디렉토리 없음"
    };

    let attached_info = if channel_data.agent_sessions.is_empty() {
        "*(바인딩된 세션 없음)*".to_string()
    } else {
        channel_data
            .agent_sessions
            .iter()
            .map(|(k, v)| format!("  - **{}:** {}", k, v))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let model_overrides = if channel_data.agent_models.is_empty() {
        "기본 설정 사용".to_string()
    } else {
        channel_data
            .agent_models
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let lock_state = match ctx.data().channel_gate.active_job(channel_id) {
        Some(job) => format!(
            "🔒 실행 중 ({}, {}, {} 시작 / 대기 {}건)",
            job.agent_key,
            job.caller,
            job.started_at_kst,
            ctx.data().channel_gate.queued_count(channel_id)
        ),
        None => "🟢 유휴 (대기 0건)".to_string(),
    };

    let active_tasks = ctx.data().task_tracker.active_count();
    let whitelist_line = if !cfg.allowed_users.is_empty() || !cfg.allowed_roles.is_empty() {
        format!(
            "🔒 활성화 (허용 사용자: {}명 · 허용 역할: {}개)",
            cfg.allowed_users.len(),
            cfg.allowed_roles.len()
        )
    } else {
        "ℹ️ 미설정 (전체 사용자 허용)".to_string()
    };
    let upd = ctx.data().auto_update_status.read().await.clone();
    let auto_update_line = if upd.enabled {
        let checked = upd.last_checked_at.as_deref().unwrap_or("점검 전");
        format!(
            "✅ 활성화 ({}/{} · {}s 주기 · 최근: {} · 상태: {} · 활성 작업: {}건)",
            upd.remote, upd.branch, upd.interval_secs, checked, upd.last_state, active_tasks
        )
    } else {
        format!("ℹ️ 비활성화 (활성 작업: {}건)", active_tasks)
    };

    let report = format!(
        "### 🛰️ Orbital Core v2 (Rust) 시스템 헬스 체크\n\n\
         • **빌드 버전:** {} (commit: {}, 빌드: {})\n\
         • **실행 환경:** {}\n\
         • **사용자 화이트리스트:** {}\n\
         • **자동 업데이트:** {}\n\n\
         **[호스트 볼륨 마운트 현황 (Single Source of Truth)]**\n\
         • **작업 공간 (/workspace):** {} ({})\n\
         • **Antigravity CLI:** {} ({})\n\
         • **Codex CLI:** {} ({})\n\
         • **OpenCode CLI:** {} ({})\n\
         • **Gemini 세션 디렉토리:** {} ({})\n\n\
         ━━━━━━━━━━━━━━━━━━━━━━\n\n\
         **[현재 채널 ({}) 세션 상태]**\n\
         • **작업 디렉토리:** {}\n\
         • **실행 락 상태:** {}\n\
         • **모델 오버라이드:** {}\n\
         • **공유 핸드오프 원장:** {}건\n\
         • **에이전트 세션 바인딩:**\n{}\n\n\
         -# Orbital Core v2 ({}) | Rust 2021 + Serenity/Poise + Tokio Async Engine",
        version::VERSION,
        version::GIT_COMMIT,
        version::BUILD_TIME,
        cfg.orbital_env,
        whitelist_line,
        auto_update_line,
        cfg.default_workspace.display(),
        ws_ok,
        cfg.agy_path.display(),
        agy_ok,
        cfg.codex_path.display(),
        cdx_ok,
        cfg.opencode_path.display(),
        oc_ok,
        cfg.gemini_dir.display(),
        gemini_ok,
        channel_id,
        channel_data.working_dir,
        lock_state,
        model_overrides,
        channel_data.handoff_ledger.len(),
        attached_info,
        version::VERSION
    );

    ctx.say(report).await?;
    Ok(())
}
