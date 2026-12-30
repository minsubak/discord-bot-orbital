use crate::adapters::{AgentEvent, AgentEventType, ExecutionContext, TokenUsage};
use crate::bot::deliverables;
use crate::bot::webhook::{send_silent_channel_chunks, AgentPersona, DISCORD_SAFE_CHUNK_CHARS};
use crate::bot::Data;
use crate::orchestrator::handoff::collect_git_status_summary;
use crate::orchestrator::ChannelExecGuard;
use poise::serenity_prelude as serenity;
use tokio::sync::mpsc;
use tracing::error;

/// 단일 에이전트 스트리밍 턴의 실행 결과입니다.
#[derive(Debug, Default)]
pub struct SingleTurnOutcome {
    pub output: String,
    pub errors: Vec<String>,
    pub usage: Option<TokenUsage>,
    pub session_id: Option<String>,
}

/// 주어진 채널 ID가 스레드(공개/비공개/뉴스)인지 판별합니다.
pub async fn is_thread_channel(http: &serenity::Http, channel_id: serenity::ChannelId) -> bool {
    channel_id
        .to_channel(http)
        .await
        .ok()
        .and_then(|c| c.guild())
        .map(|gc| {
            matches!(
                gc.kind,
                serenity::ChannelType::PublicThread
                    | serenity::ChannelType::PrivateThread
                    | serenity::ChannelType::NewsThread
            )
        })
        .unwrap_or(false)
}

/// 동일 채널에 다른 에이전트 작업이 이미 실행 중이면 대기 안내(무음)를 1회 남긴 뒤 락을 획득합니다.
pub async fn acquire_channel_lock_with_notice(
    http: &serenity::Http,
    data: &Data,
    channel_id: serenity::ChannelId,
    agent_label: &str,
    caller: &str,
) -> ChannelExecGuard {
    let ch_num = channel_id.get();
    match data.channel_gate.try_acquire(ch_num, agent_label, caller) {
        Ok(guard) => guard,
        Err(active_opt) => {
            let notice = match active_opt {
                Some(active) => format!(
                    "-# ⏳ **[작업 대기 중]** 현재 **{}** ({}, {} 시작) 완료 후 **{}** 작업을 이어서 실행합니다.",
                    active.agent_key, active.caller, active.started_at_kst, agent_label
                ),
                None => format!(
                    "-# ⏳ **[작업 대기 중]** 선행 작업 완료 후 **{}** 작업을 이어서 실행합니다.",
                    agent_label
                ),
            };
            let _ = channel_id
                .send_message(
                    http,
                    serenity::CreateMessage::new()
                        .content(notice)
                        .flags(serenity::MessageFlags::SUPPRESS_NOTIFICATIONS),
                )
                .await;
            data.channel_gate.acquire(ch_num, agent_label, caller).await
        }
    }
}

/// 봇 자신의 무음 앵커 메시지에 로그 스레드를 생성해, 사용자 자동 참여 및 좌측 사이드바 알림을 차단합니다.
pub async fn create_silent_log_thread(
    http: &serenity::Http,
    channel_id: serenity::ChannelId,
    persona: AgentPersona,
    header_msg: &str,
) -> (Option<serenity::Message>, Option<serenity::GuildChannel>) {
    let anchor = channel_id
        .send_message(
            http,
            serenity::CreateMessage::new()
                .content(format!("🔄 **{}** 작업 진행 중...", persona.display_name()))
                .flags(serenity::MessageFlags::SUPPRESS_NOTIFICATIONS),
        )
        .await
        .ok();

    let Some(anchor_msg) = anchor else {
        return (None, None);
    };

    let time_str = chrono::Local::now().format("%H:%M:%S").to_string();
    let thread_title = format!(
        "🧵 [{}] 작업 상세 로그 ({})",
        persona.display_name(),
        time_str
    );

    let thread = channel_id
        .create_thread_from_message(
            http,
            anchor_msg.id,
            serenity::CreateThread::new(thread_title)
                .auto_archive_duration(serenity::AutoArchiveDuration::OneHour),
        )
        .await
        .ok();

    if let Some(ref t) = thread {
        send_silent_channel_chunks(http, t.id, header_msg).await;
    }

    (Some(anchor_msg), thread)
}

/// 로그 스레드에 완료 요약을 무음으로 기록하고 자동 보관(archived)한 뒤 앵커 메시지를 갱신합니다.
pub async fn finish_silent_log_thread(
    http: &serenity::Http,
    anchor_msg: Option<serenity::Message>,
    thread_channel: Option<&serenity::GuildChannel>,
    thread_summary: &str,
    anchor_summary: &str,
) {
    if let Some(t) = thread_channel {
        send_silent_channel_chunks(http, t.id, thread_summary).await;
        let _ = t
            .id
            .edit_thread(http, serenity::EditThread::new().archived(true))
            .await;
    }
    if let Some(mut anchor) = anchor_msg {
        let _ = anchor
            .edit(http, serenity::EditMessage::new().content(anchor_summary))
            .await;
    }
}

/// 이전 타 에이전트의 Delta 핸드오프 블록을 프롬프트 상단에 결합합니다(미열람 기록이 없으면 원문 유지).
pub async fn attach_delta_handoff(
    data: &Data,
    channel_id: u64,
    agent_key: &str,
    working_dir: &str,
    base_prompt: &str,
) -> String {
    let (delta_opt, _max_seq) = data
        .session_mgr
        .build_delta_handoff(channel_id, agent_key, working_dir)
        .await;
    if let Some(delta) = delta_opt {
        format!("{}\n\n{}", delta, base_prompt)
    } else {
        base_prompt.to_string()
    }
}

/// 단일 에이전트 스트리밍 1턴을 공통으로 실행하고, 세션 ID 저장·무음 로그 출력·사용량 집계를 처리합니다.
#[allow(clippy::too_many_arguments)]
pub async fn execute_single_turn(
    http: &serenity::Http,
    data: &Data,
    channel_id: serenity::ChannelId,
    is_thread: bool,
    thread_channel: Option<&serenity::GuildChannel>,
    agent_key: &str,
    prompt: &str,
    exec_ctx: ExecutionContext,
) -> SingleTurnOutcome {
    let channel_id_num = channel_id.get();
    let (tx, mut rx) = mpsc::channel(100);
    let agy = data.agy_adapter.clone();
    let cdx = data.codex_adapter.clone();
    let oc = data.opencode_adapter.clone();
    let agent_owned = agent_key.to_lowercase();
    let prompt_owned = prompt.to_string();
    let mut current_session_id = exec_ctx.session_id.clone();

    tokio::spawn(async move {
        let res = match agent_owned.as_str() {
            "antigravity" => agy.run_stream(&prompt_owned, &exec_ctx, tx.clone()).await,
            "codex" => cdx.run_stream(&prompt_owned, &exec_ctx, tx.clone()).await,
            "opencode" => oc.run_stream(&prompt_owned, &exec_ctx, tx.clone()).await,
            other => Err(anyhow::anyhow!("지원하지 않는 에이전트 키입니다: {}", other)),
        };
        if let Err(e) = res {
            error!("에이전트({}) 실행 실패: {}", agent_owned, e);
            let _ = tx
                .send(AgentEvent::new(
                    AgentEventType::Error,
                    format!("❌ **[{} 실행 오류]** {}", agent_owned, e),
                    agent_owned,
                ))
                .await;
            let _ = tx
                .send(AgentEvent::new(
                    AgentEventType::Done,
                    String::new(),
                    "runner",
                ))
                .await;
        }
    });

    let mut outcome = SingleTurnOutcome {
        session_id: current_session_id.clone(),
        ..Default::default()
    };

    while let Some(ev) = rx.recv().await {
        match ev.event_type {
            AgentEventType::Chunk => {
                outcome.output.push_str(&ev.content);
            }
            AgentEventType::SessionId => {
                if current_session_id.as_deref() != Some(ev.content.as_str()) {
                    current_session_id = Some(ev.content.clone());
                    outcome.session_id = Some(ev.content.clone());
                    let _ = data
                        .session_mgr
                        .attach_agent_session(channel_id_num, agent_key, &ev.content, None)
                        .await;
                }
            }
            AgentEventType::Error => {
                if !outcome.errors.contains(&ev.content) {
                    outcome.errors.push(ev.content.clone());
                }
                if let Some(t) = thread_channel {
                    send_silent_channel_chunks(http, t.id, &ev.content).await;
                } else if is_thread {
                    send_silent_channel_chunks(http, channel_id, &ev.content).await;
                }
            }
            AgentEventType::ToolUse | AgentEventType::ToolResult | AgentEventType::Thinking => {
                if let Some(t) = thread_channel {
                    send_silent_channel_chunks(http, t.id, &ev.content).await;
                } else if is_thread {
                    send_silent_channel_chunks(http, channel_id, &ev.content).await;
                }
            }
            AgentEventType::Usage => {
                if let Some(u) = ev.usage {
                    outcome.usage = Some(u);
                }
            }
            AgentEventType::Done => break,
        }
    }

    outcome
}

/// 마스킹된 본문 전송 후, 산출물 첨부 기능이 켜져 있으면 실행 가능 코드블록/장문 마크다운 파일을 전송합니다.
pub async fn send_response_and_deliverables(
    http: &serenity::Http,
    data: &Data,
    channel_id: serenity::ChannelId,
    persona: AgentPersona,
    sanitized_output: &str,
) {
    if sanitized_output.trim().is_empty() {
        return;
    }
    data.webhook_delivery
        .send_persona_or_channel(http, channel_id, persona, sanitized_output, None)
        .await;

    if data.config.enable_deliverables {
        let files =
            deliverables::extract_deliverables(sanitized_output, DISCORD_SAFE_CHUNK_CHARS);
        if !files.is_empty() {
            deliverables::send_deliverables(http, channel_id, &files).await;
        }
    }
}

/// 완료된 턴을 채널 공유 핸드오프 원장에 기록합니다 (커밋 정보가 없으면 실시간 `git status` 파일 목록 사용).
#[allow(clippy::too_many_arguments)]
pub async fn record_turn_to_ledger(
    data: &Data,
    channel_id: u64,
    agent_key: &str,
    caller: &str,
    working_dir: &str,
    raw_request: &str,
    response: &str,
    commit_info: Option<&crate::orchestrator::git_manager::GitCommitInfo>,
) {
    let (changed_files, commit_sha) = if let Some(ci) = commit_info {
        (ci.files.clone(), Some(ci.commit_sha.clone()))
    } else {
        let (files, _) = collect_git_status_summary(working_dir).await;
        (files, None)
    };
    let _ = data
        .session_mgr
        .record_handoff_turn(
            channel_id,
            agent_key,
            caller,
            raw_request,
            response,
            changed_files,
            commit_sha,
        )
        .await;
}
