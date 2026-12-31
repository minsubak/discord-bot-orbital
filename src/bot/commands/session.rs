use crate::bot::routing;
use crate::bot::webhook::{send_channel_chunks, split_discord_message, AgentPersona, DISCORD_SAFE_CHUNK_CHARS};
use crate::bot::{Context, Error};
use serde_json::Value;
use std::time::Duration;
use tokio::process::Command;

/// 세션 관리 및 채널 바인딩 명령어
#[poise::command(
    slash_command,
    subcommands("attach", "list", "detach", "new_session", "sticky", "ledger", "model"),
    subcommand_required
)]
pub async fn session(_ctx: Context<'_>) -> Result<(), Error> {
    Ok(())
}

async fn send_ctx_chunks(ctx: Context<'_>, content: &str) -> Result<(), Error> {
    let chunks = split_discord_message(content, DISCORD_SAFE_CHUNK_CHARS);
    if let Some((first, rest)) = chunks.split_first() {
        ctx.say(first).await?;
        for chunk in rest {
            send_channel_chunks(ctx.http(), ctx.channel_id(), chunk).await;
        }
    }
    Ok(())
}

async fn autocomplete_session_id<'a>(
    ctx: Context<'a>,
    partial: &'a str,
) -> impl Iterator<Item = String> {
    if routing::is_user_whitelist_enabled(&ctx.data().config) {
        let member = ctx.author_member().await;
        let inline_roles = member.as_deref().map(|m| m.roles.as_slice());
        if !routing::is_user_allowed(
            ctx.serenity_context(),
            ctx.guild_id(),
            ctx.author().id,
            inline_roles,
            &ctx.data().config,
        )
        .await
        {
            return Vec::new().into_iter().take(25);
        }
    }

    let trimmed = partial.trim();
    let query = trimmed.to_lowercase();
    let mut ids: Vec<String> = Vec::new();

    // 1. 사용자가 직접 입력/붙여넣기 중인 값이 있으면 최우선 후보로 유지
    if !trimmed.is_empty() {
        ids.push(trimmed.to_string());
    }

    // 2. 세션 매니저에 기록된 모든 에이전트/디렉토리 과거 UUID 스캔 (Antigravity / Codex / OpenCode)
    let sessions = ctx.data().session_mgr.list_sessions().await;
    for (_, data) in sessions {
        for (_, sid) in data.agent_sessions {
            if (query.is_empty() || sid.to_lowercase().contains(&query)) && !ids.contains(&sid) {
                ids.push(sid);
            }
        }
        for (_, dir_map) in data.working_dir_sessions {
            for (_, sid) in dir_map {
                if (query.is_empty() || sid.to_lowercase().contains(&query)) && !ids.contains(&sid)
                {
                    ids.push(sid);
                }
            }
        }
    }

    // 3. 호스트 ~/.gemini/antigravity-cli/conversations/ 내 실제 세션 파일(UUID) 스캔
    let conv_dir = ctx
        .data()
        .config
        .gemini_dir
        .join("antigravity-cli")
        .join("conversations");
    if let Ok(mut entries) = tokio::fs::read_dir(&conv_dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if let Some(stem) = entry.path().file_stem().and_then(|s| s.to_str()) {
                let sid = stem.to_string();
                if (query.is_empty() || sid.to_lowercase().contains(&query)) && !ids.contains(&sid)
                {
                    ids.push(sid);
                }
            }
        }
    }

    // 4. OpenCode CLI가 설치되어 있으면 최근 세션 ID 목록 스캔 (1.2s 타임아웃)
    let opencode_path = &ctx.data().config.opencode_path;
    if opencode_path.is_file() {
        let out_res = tokio::time::timeout(
            Duration::from_millis(1200),
            Command::new(opencode_path)
                .args(["session", "list", "--format", "json", "-n", "15"])
                .output(),
        )
        .await;
        if let Ok(Ok(output)) = out_res {
            if output.status.success() {
                if let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&output.stdout) {
                    for item in items {
                        if let Some(sid) = item.get("id").and_then(|v| v.as_str()) {
                            if (query.is_empty() || sid.to_lowercase().contains(&query))
                                && !ids.iter().any(|existing| existing == sid)
                            {
                                ids.push(sid.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    ids.into_iter().take(25)
}

async fn autocomplete_model<'a>(
    ctx: Context<'a>,
    partial: &'a str,
) -> impl Iterator<Item = String> {
    if routing::is_user_whitelist_enabled(&ctx.data().config) {
        let member = ctx.author_member().await;
        let inline_roles = member.as_deref().map(|m| m.roles.as_slice());
        if !routing::is_user_allowed(
            ctx.serenity_context(),
            ctx.guild_id(),
            ctx.author().id,
            inline_roles,
            &ctx.data().config,
        )
        .await
        {
            return Vec::new().into_iter().take(25);
        }
    }

    let trimmed = partial.trim();
    let query = trimmed.to_lowercase();
    let mut models: Vec<String> = Vec::new();

    if !trimmed.is_empty() {
        models.push(trimmed.to_string());
    }

    for preset in [
        "default",
        "opencode/big-pickle",
        "opencode/deepseek-v4.1-flash-free",
        "opencode/mimo-v2.6-flash-free",
    ] {
        if (query.is_empty() || preset.to_lowercase().contains(&query))
            && !models.iter().any(|m| m == preset)
        {
            models.push(preset.to_string());
        }
    }

    let opencode_path = &ctx.data().config.opencode_path;
    if opencode_path.is_file() {
        let out_res = tokio::time::timeout(
            Duration::from_millis(1200),
            Command::new(opencode_path).args(["models"]).output(),
        )
        .await;
        if let Ok(Ok(output)) = out_res {
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                for line in text.lines() {
                    let m = line.trim();
                    if m.is_empty() || !m.contains('/') {
                        continue;
                    }
                    if (query.is_empty() || m.to_lowercase().contains(&query))
                        && !models.iter().any(|existing| existing == m)
                    {
                        models.push(m.to_string());
                    }
                }
            }
        }
    }

    models.into_iter().take(25)
}

#[derive(Copy, Clone, Debug, poise::ChoiceParameter)]
pub enum AgentChoice {
    #[name = "🪐 Antigravity (agy)"]
    Antigravity,
    #[name = "⚡ Codex (cdx)"]
    Codex,
    #[name = "🌊 OpenCode (oc)"]
    OpenCode,
}

impl AgentChoice {
    pub fn key(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Antigravity => "🪐 Antigravity",
            Self::Codex => "⚡ Codex",
            Self::OpenCode => "🌊 OpenCode",
        }
    }

    pub fn persona(self) -> AgentPersona {
        match self {
            Self::Antigravity => AgentPersona::Antigravity,
            Self::Codex => AgentPersona::Codex,
            Self::OpenCode => AgentPersona::OpenCode,
        }
    }
}

/// 특정 세션 ID를 현재 채널에 연결(Attach)합니다.
#[poise::command(slash_command)]
pub async fn attach(
    ctx: Context<'_>,
    #[description = "연결할 세션 UUID"]
    #[autocomplete = "autocomplete_session_id"]
    session_id: String,
    #[description = "대상 에이전트"] agent: Option<AgentChoice>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let target = agent.unwrap_or(AgentChoice::Antigravity);

    let session_mgr = &ctx.data().session_mgr;
    session_mgr
        .attach_agent_session(channel_id, target.key(), &session_id, None)
        .await?;

    let msg = format!(
        "✅ **[세션 연결 완료]**\n\
         • **채널 ID:** {}\n\
         • **에이전트:** {}\n\
         • **세션 ID:** {}\n\
         이제 이 채널에서의 모든 대화가 지정된 호스트 세션 컨텍스트와 영구 동기화됩니다.",
        channel_id,
        target.display_name(),
        session_id
    );

    ctx.say(msg).await?;
    Ok(())
}

/// 현재 채널 및 전체 활성 세션, 모델 프로필, 공유 원장 요약을 조회합니다.
#[poise::command(slash_command)]
pub async fn list(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let session_mgr = &ctx.data().session_mgr;
    let current = session_mgr.get_channel_session(channel_id).await;
    let all = session_mgr.list_sessions().await;

    let current_info = if current.agent_sessions.is_empty() {
        "*(연결된 세션 없음)*".to_string()
    } else {
        current
            .agent_sessions
            .iter()
            .map(|(k, v)| format!("• **{}:** {}", k, v))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let cfg = &ctx.data().config;
    let model_info = [
        AgentChoice::Antigravity,
        AgentChoice::Codex,
        AgentChoice::OpenCode,
    ]
    .iter()
    .map(|agent| {
        let key = agent.key();
        let value = if let Some(ch_model) = current.agent_models.get(key) {
            format!("{} (채널 지정)", ch_model)
        } else if let Some(env_model) = cfg.default_model_for(key) {
            format!("{} (.env 기본값)", env_model)
        } else {
            "CLI 자체 기본값".to_string()
        };
        format!("• **{}:** {}", agent.display_name(), value)
    })
    .collect::<Vec<_>>()
    .join("\n");

    let latest_seq = current.handoff_ledger.iter().map(|e| e.seq).max().unwrap_or(0);
    let sync_info = if current.agent_last_seen_seq.is_empty() {
        "*(동기화 기록 없음)*".to_string()
    } else {
        current
            .agent_last_seen_seq
            .iter()
            .map(|(k, seq)| format!("{} ({}/{})", k, seq, latest_seq))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let recent_ledger = if current.handoff_ledger.is_empty() {
        "*(원장 기록 없음)*".to_string()
    } else {
        current
            .handoff_ledger
            .iter()
            .rev()
            .take(3)
            .rev()
            .map(|e| {
                format!(
                    "• #{} [{}] **{}** — {}",
                    e.seq, e.timestamp_kst, e.agent, e.conclusion
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut all_info = String::new();
    for (cid, data) in all {
        all_info.push_str(&format!(
            "**• 채널 {}** (작업경로: {}):\n",
            cid, data.working_dir
        ));
        for (k, v) in data.agent_sessions {
            all_info.push_str(&format!("  - {}: {}\n", k, v));
        }
    }
    if all_info.is_empty() {
        all_info = "*(보존된 세션 기록 없음)*".to_string();
    }

    let sticky_status = match current.sticky_agent {
        Some(ref a) => format!("활성화 ({})", a),
        None => "비활성화".to_string(),
    };

    let reply = format!(
        "### 🛰️ Orbital 세션 상태 목록\n\n\
         **[현재 채널 ({}) 바인딩 세션]**\n{}\n\
         • **작업 공간:** {}\n\
         • **상시 감시(Sticky) 모드:** {}\n\n\
         **[에이전트별 모델 프로필]**\n{}\n\n\
         **[공유 핸드오프 원장 ({}건)]**\n\
         • **동기화 시점:** {}\n{}\n\n\
         ━━━━━━━━━━━━━━━━━━━━━━\n\n\
         **[호스트 보존 세션 전체 현황]**\n{}",
        channel_id,
        current_info,
        current.working_dir,
        sticky_status,
        model_info,
        current.handoff_ledger.len(),
        sync_info,
        recent_ledger,
        all_info
    );

    send_ctx_chunks(ctx, &reply).await?;
    Ok(())
}

/// 현재 채널의 세션 연결을 해제(Detach)합니다.
#[poise::command(slash_command)]
pub async fn detach(
    ctx: Context<'_>,
    #[description = "특정 에이전트만 해제할 경우 선택"] agent: Option<AgentChoice>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let agent_name = agent.map(AgentChoice::key);

    let session_mgr = &ctx.data().session_mgr;
    let removed = session_mgr.detach_channel(channel_id, agent_name).await?;

    if removed {
        ctx.say("🔌 현재 채널의 세션 바인딩이 안전하게 해제되었습니다.")
            .await?;
    } else {
        ctx.say("ℹ️ 현재 채널에 연결된 세션이 없습니다.").await?;
    }

    Ok(())
}

/// 새로운 대화 세션을 생성합니다.
#[poise::command(slash_command, rename = "new")]
pub async fn new_session(
    ctx: Context<'_>,
    #[description = "신규 세션을 시작할 에이전트"] agent: Option<AgentChoice>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let target = agent.unwrap_or(AgentChoice::Antigravity);

    let new_id = uuid::Uuid::new_v4().to_string();
    let session_mgr = &ctx.data().session_mgr;
    session_mgr
        .attach_agent_session(channel_id, target.key(), &new_id, None)
        .await?;

    ctx.say(format!(
        "✨ **[신규 세션 발급 완료]**\n\
         • **에이전트:** {}\n\
         • **신규 세션 ID:** {}\n\
         지금부터 호스트 세션 파일이 새로 생성되어 대화가 기록됩니다.",
        target.display_name(),
        new_id
    ))
    .await?;

    Ok(())
}

/// 현재 채널에서 /ask 없이 일반 메시지를 상시 감시하고 자동 응답하는 상시 모드를 설정합니다.
#[poise::command(slash_command)]
pub async fn sticky(
    ctx: Context<'_>,
    #[description = "상시 활성화 여부 (true: 활성화, false: 비활성화)"] enabled: bool,
    #[description = "상시 감시할 에이전트 (생략 시 기본: Antigravity)"] agent: Option<AgentChoice>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let session_mgr = &ctx.data().session_mgr;

    if enabled {
        let target = agent.unwrap_or(AgentChoice::Antigravity);
        session_mgr
            .set_sticky_agent(channel_id, Some(target.key().to_string()))
            .await?;

        let msg = format!(
            "📌 **[상시 채팅 감시(Sticky) 모드 활성화]**\n\
             • **채널 ID:** {}\n\
             • **전담 에이전트:** {}\n\
             이제 이 채널에서 /ask 명령어 없이 일반 텍스트로 대화해도 지정된 에이전트가 상시 감시하여 자동으로 답변합니다.",
            channel_id,
            target.display_name()
        );
        ctx.say(msg).await?;
    } else {
        session_mgr.set_sticky_agent(channel_id, None).await?;
        ctx.say("🔓 현재 채널의 상시 채팅 감시(Sticky) 모드가 비활성화되었습니다.")
            .await?;
    }

    Ok(())
}

/// 현재 채널의 공유 핸드오프 원장(Delta 기억)을 조회하거나 초기화합니다.
#[poise::command(slash_command)]
pub async fn ledger(
    ctx: Context<'_>,
    #[description = "표시할 최근 항목 수 (기본: 5, 최대: 20)"] limit: Option<usize>,
    #[description = "true 지정 시 현재 채널 원장을 초기화합니다"] clear: Option<bool>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let session_mgr = &ctx.data().session_mgr;

    if clear.unwrap_or(false) {
        let removed = session_mgr.clear_handoff_ledger(channel_id).await?;
        ctx.say(format!(
            "🧹 현재 채널의 공유 핸드오프 원장을 초기화했습니다. (삭제: {}건)",
            removed
        ))
        .await?;
        return Ok(());
    }

    let data = session_mgr.get_channel_session(channel_id).await;
    if data.handoff_ledger.is_empty() {
        ctx.say("ℹ️ 현재 채널에 기록된 공유 핸드오프 원장 내역이 없습니다.")
            .await?;
        return Ok(());
    }

    let take_n = limit.unwrap_or(5).clamp(1, 20);
    let latest_seq = data.handoff_ledger.iter().map(|e| e.seq).max().unwrap_or(0);
    let sync_line = if data.agent_last_seen_seq.is_empty() {
        "*(동기화 기록 없음)*".to_string()
    } else {
        data.agent_last_seen_seq
            .iter()
            .map(|(k, seq)| format!("{} {}/{}", k, seq, latest_seq))
            .collect::<Vec<_>>()
            .join(" · ")
    };

    let mut entries: Vec<String> = Vec::new();
    for e in data.handoff_ledger.iter().rev().take(take_n).rev() {
        let files_part = if e.changed_files.is_empty() {
            String::new()
        } else {
            format!("\n  - 변경 파일: {}", e.changed_files.join(", "))
        };
        let commit_part = e
            .commit_sha
            .as_deref()
            .map(|sha| format!(" (커밋: {})", sha))
            .unwrap_or_default();
        entries.push(format!(
            "• **#{} [{}] {}** (호출: {}){}\n  - 요청: {}\n  - 결론: {}{}",
            e.seq,
            e.timestamp_kst,
            e.agent,
            e.caller,
            commit_part,
            e.request_summary,
            e.conclusion,
            files_part
        ));
    }

    let report = format!(
        "### 📒 채널 공유 핸드오프 원장 (총 {}건 중 최근 {}건)\n\
         • **에이전트 동기화:** {}\n\n{}",
        data.handoff_ledger.len(),
        entries.len(),
        sync_line,
        entries.join("\n\n")
    );

    send_ctx_chunks(ctx, &report).await?;
    Ok(())
}

/// 현재 채널에서 특정 에이전트가 사용할 세부 모델 오버라이드를 지정하거나 초기화합니다.
#[poise::command(slash_command)]
pub async fn model(
    ctx: Context<'_>,
    #[description = "대상 에이전트"] agent: AgentChoice,
    #[description = "지정할 모델명 (생략 또는 default 입력 시 기본값 복귀)"]
    #[autocomplete = "autocomplete_model"]
    model: Option<String>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let channel_id = ctx.channel_id().get();
    let session_mgr = &ctx.data().session_mgr;

    let normalized = model
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !matches!(s.to_lowercase().as_str(), "default" | "reset" | "none"));

    session_mgr
        .set_agent_model(channel_id, agent.key(), normalized.clone())
        .await?;

    match normalized {
        Some(m) => {
            ctx.say(format!(
                "🎛️ **[모델 프로필 지정 완료]**\n• **에이전트:** {}\n• **모델:** {}\n다음 턴부터 즉시 반영됩니다.",
                agent.display_name(),
                m
            ))
            .await?;
        }
        None => {
            let fallback = match ctx.data().config.default_model_for(agent.key()) {
                Some(m) => format!("{} (.env 기본값)", m),
                None => "CLI 자체 기본값".to_string(),
            };
            ctx.say(format!(
                "🔄 **[모델 프로필 초기화]**\n• **에이전트:** {}\n적용 모델: **{}**",
                agent.display_name(),
                fallback
            ))
            .await?;
        }
    }
    Ok(())
}
