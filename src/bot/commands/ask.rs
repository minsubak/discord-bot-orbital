use crate::adapters::{AgentEvent, AgentEventType, ExecutionContext};
use crate::bot::commands::session::AgentChoice;
use crate::bot::context;
use crate::bot::deliverables;
use crate::bot::question_ui;
use crate::bot::runner;
use crate::bot::webhook::{
    prepend_speaker_badge, send_channel_chunks, send_silent_channel_chunks, split_discord_message,
    DISCORD_SAFE_CHUNK_CHARS,
};
use crate::bot::{Context, Error};
use crate::orchestrator::SafetyGuard;
use poise::serenity_prelude as serenity;
use tokio::sync::mpsc;
use tracing::error;

const MAX_INTERACTIVE_ROUNDS: usize = 5;

/// 특정 에이전트(Antigravity / Codex / OpenCode)에게 직접 질문 및 작업을 지시합니다.
#[poise::command(slash_command)]
pub async fn ask(
    ctx: Context<'_>,
    #[description = "작업을 지시할 에이전트"] agent: AgentChoice,
    #[description = "질문 또는 작업 지시 내용"] prompt: String,
    #[description = "분석할 첨부 이미지 또는 파일 (선택)"] attachment: Option<serenity::Attachment>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let caller_name = ctx.author().name.clone();
    if let Err(reject_reason) = SafetyGuard::validate_prompt(&prompt, &caller_name) {
        ctx.say(reject_reason).await?;
        return Ok(());
    }

    let channel_id_num = ctx.channel_id().get();
    let session_mgr = &ctx.data().session_mgr;
    let channel_data = session_mgr.get_channel_session(channel_id_num).await;

    let agent_key = agent.key();
    let persona = agent.persona();
    let mut current_session_id = channel_data.agent_sessions.get(agent_key).cloned();
    let working_dir = channel_data.working_dir;
    let enriched = context::build_channel_context(
        ctx.serenity_context(),
        ctx.channel_id(),
        attachment.as_ref(),
        &prompt,
    )
    .await;
    let att_note = if enriched.saved_attachments.is_empty() {
        String::new()
    } else {
        format!("\n📎 첨부 {}건 저장됨", enriched.saved_attachments.len())
    };
    let mut current_prompt = runner::attach_delta_handoff(
        ctx.data(),
        channel_id_num,
        agent_key,
        &working_dir,
        &enriched.prompt,
    )
    .await;
    let initial_caller_name = caller_name.clone();
    let mut current_caller = caller_name;

    let time_str = chrono::Local::now().format("%H:%M:%S").to_string();
    let thread_title = format!(
        "🧵 [{}] 작업 상세 로그 ({})",
        persona.display_name(),
        time_str
    );
    let mut current_status = format!("🚀 **{}** 작업 시작...", persona.display_name());
    let initial_msg = ctx.say(&current_status).await?;

    let channel_id = ctx.channel_id();
    let is_thread_channel = runner::is_thread_channel(ctx.http(), channel_id).await;

    // 작업 상세 로그용 스레드 생성 (채널이 이미 스레드가 아닌 경우)
    let thread_channel = if !is_thread_channel {
        if let Ok(msg) = initial_msg.message().await {
            ctx.channel_id()
                .create_thread_from_message(
                    ctx.http(),
                    msg.id,
                    serenity::CreateThread::new(thread_title)
                        .auto_archive_duration(serenity::AutoArchiveDuration::OneHour),
                )
                .await
                .ok()
        } else {
            None
        }
    } else {
        None
    };

    if let Some(ref t) = thread_channel {
        send_silent_channel_chunks(
            ctx.http(),
            t.id,
            &format!("📥 **[질문 내용]**\n{}{}", prompt, att_note),
        )
        .await;
    }

    let mut last_usage: Option<crate::adapters::TokenUsage> = None;
    let mut final_full_output = String::new();
    let webhook_del = &ctx.data().webhook_delivery;

    for round in 0..MAX_INTERACTIVE_ROUNDS {
        let model_override = ctx
            .data()
            .resolve_model_override(channel_id_num, agent_key)
            .await;

        // 동일 채널 동시 수정 충돌 방지 락 획득 (질문 UI 대기 진입 전 해제)
        let channel_guard = runner::acquire_channel_lock_with_notice(
            ctx.http(),
            ctx.data(),
            channel_id,
            agent_key,
            &current_caller,
        )
        .await;

        let exec_ctx = ExecutionContext {
            session_id: current_session_id.clone(),
            working_dir: working_dir.clone(),
            caller_name: current_caller.clone(),
            model_override,
        };

        let typing = channel_id.start_typing(&ctx.serenity_context().http);

        let (tx, mut rx) = mpsc::channel(100);
        let agy_adapter = ctx.data().agy_adapter.clone();
        let codex_adapter = ctx.data().codex_adapter.clone();
        let opencode_adapter = ctx.data().opencode_adapter.clone();
        let wrapped_prompt = question_ui::wrap_prompt_with_question_protocol(&current_prompt);

        tokio::spawn(async move {
            let res = match agent_key {
                "antigravity" => {
                    agy_adapter
                        .run_stream(&wrapped_prompt, &exec_ctx, tx.clone())
                        .await
                }
                "codex" => {
                    codex_adapter
                        .run_stream(&wrapped_prompt, &exec_ctx, tx.clone())
                        .await
                }
                "opencode" => {
                    opencode_adapter
                        .run_stream(&wrapped_prompt, &exec_ctx, tx.clone())
                        .await
                }
                other => Err(anyhow::anyhow!("지원하지 않는 에이전트 키: {}", other)),
            };
            if let Err(e) = res {
                error!("에이전트 실행 실패: {}", e);
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Error,
                        format!("❌ **[실행 오류]** {}", e),
                        agent_key,
                    ))
                    .await;
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Done,
                        String::new(),
                        agent_key,
                    ))
                    .await;
            }
        });

        let mut full_output = String::new();
        let mut round_errors: Vec<String> = Vec::new();
        while let Some(event) = rx.recv().await {
            match event.event_type {
                AgentEventType::Chunk => {
                    full_output.push_str(&event.content);
                }
                AgentEventType::SessionId => {
                    current_session_id = Some(event.content.clone());
                    let _ = session_mgr
                        .attach_agent_session(channel_id.get(), agent_key, &event.content, None)
                        .await;
                }
                AgentEventType::Error => {
                    if !round_errors.contains(&event.content) {
                        round_errors.push(event.content.clone());
                    }
                    if let Some(ref t) = thread_channel {
                        send_silent_channel_chunks(ctx.http(), t.id, &event.content).await;
                    } else if is_thread_channel {
                        send_silent_channel_chunks(ctx.http(), ctx.channel_id(), &event.content)
                            .await;
                    } else {
                        current_status = format!("{}\n{}", current_status, event.content);
                        let preview = split_discord_message(&current_status, DISCORD_SAFE_CHUNK_CHARS)
                            .into_iter()
                            .last()
                            .unwrap_or_default();
                        let _ = initial_msg
                            .edit(ctx, poise::CreateReply::default().content(preview))
                            .await;
                    }
                }
                AgentEventType::ToolUse | AgentEventType::ToolResult | AgentEventType::Thinking => {
                    if let Some(ref t) = thread_channel {
                        send_silent_channel_chunks(ctx.http(), t.id, &event.content).await;
                    } else if is_thread_channel {
                        send_silent_channel_chunks(ctx.http(), ctx.channel_id(), &event.content)
                            .await;
                    } else {
                        current_status = format!("{}\n{}", current_status, event.content);
                        let preview = split_discord_message(&current_status, DISCORD_SAFE_CHUNK_CHARS)
                            .into_iter()
                            .last()
                            .unwrap_or_default();
                        let _ = initial_msg
                            .edit(ctx, poise::CreateReply::default().content(preview))
                            .await;
                    }
                }
                AgentEventType::Usage => {
                    if let Some(u) = event.usage {
                        last_usage = Some(u);
                    }
                }
                AgentEventType::Done => break,
            }
        }
        drop(typing);
        drop(channel_guard);

        let (cleaned_output, question_payload) = question_ui::parse_orbital_questions(&full_output);
        final_full_output = cleaned_output.clone();

        let sanitized = SafetyGuard::mask_secrets(&cleaned_output);
        if !sanitized.trim().is_empty() {
            if let Err(_wh_err) = webhook_del
                .send_persona_message(persona, &sanitized, None)
                .await
            {
                let badged = prepend_speaker_badge(persona, &sanitized);
                let chunks = split_discord_message(&badged, DISCORD_SAFE_CHUNK_CHARS);
                if round == 0 {
                    if let Some((first, rest)) = chunks.split_first() {
                        let _ = initial_msg
                            .edit(ctx, poise::CreateReply::default().content(first))
                            .await;
                        for (idx, chunk) in rest.iter().enumerate() {
                            let _ = channel_id.say(ctx.http(), chunk).await;
                            if idx + 1 < rest.len() {
                                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                            }
                        }
                    }
                } else {
                    send_channel_chunks(ctx.http(), channel_id, &badged).await;
                }
            } else if round == 0 {
                let status_label = if question_payload.is_some() {
                    format!("🤔 **{}** 사용자 응답 대기 중...", persona.display_name())
                } else {
                    format!("✅ **{}** 완료", persona.display_name())
                };
                let _ = initial_msg
                    .edit(ctx, poise::CreateReply::default().content(status_label))
                    .await;
            }

            if ctx.data().config.enable_deliverables {
                let files =
                    deliverables::extract_deliverables(&sanitized, DISCORD_SAFE_CHUNK_CHARS);
                if !files.is_empty() {
                    deliverables::send_deliverables(ctx.http(), channel_id, &files).await;
                }
            }
        } else if question_payload.is_none() && !round_errors.is_empty() {
            let err_summary = SafetyGuard::mask_secrets(&round_errors.join("\n"));
            send_channel_chunks(ctx.http(), channel_id, &err_summary).await;
        } else if question_payload.is_none() && round == 0 {
            let _ = initial_msg
                .edit(
                    ctx,
                    poise::CreateReply::default().content("*(응답 내용 없음)*"),
                )
                .await;
        }

        // 대화형 질문 블록이 있으면 버튼/드롭다운 UI 렌더링 후 사용자 응답 대기 및 자동 재개
        if let Some(payload) = question_payload {
            if let Some(ref t) = thread_channel {
                send_silent_channel_chunks(
                    ctx.http(),
                    t.id,
                    &format!(
                        "🤔 **[대화형 질문 UI 전송]** {}개 질문 응답 대기 중",
                        payload.questions.len()
                    ),
                )
                .await;
            }

            if let Some((answer_prompt, responder)) = question_ui::present_and_collect_question(
                ctx.serenity_context(),
                channel_id,
                &payload,
                persona.display_name(),
                &ctx.data().config,
            )
            .await
            {
                if let Some(ref t) = thread_channel {
                    send_silent_channel_chunks(
                        ctx.http(),
                        t.id,
                        &format!("💬 **[응답 수신 ({})]** 세션 자동 재개", responder),
                    )
                    .await;
                }
                current_prompt = answer_prompt;
                current_caller = responder;
                continue;
            }
        }

        break;
    }

    // Git 자동 커밋 수행 (에이전트가 파일을 생성/수정한 경우)
    let commit_info = ctx
        .data()
        .git_committer
        .auto_commit(&working_dir, agent_key, &prompt, Some(&final_full_output))
        .await;

    // 채널 공유 핸드오프 원장에 이번 턴 결론·변경 파일·커밋 SHA 기록
    runner::record_turn_to_ledger(
        ctx.data(),
        channel_id_num,
        agent_key,
        &initial_caller_name,
        &working_dir,
        &prompt,
        &final_full_output,
        commit_info.as_ref(),
    )
    .await;

    if let Some(ref t) = thread_channel {
        let mut completion_msg = format!(
            "✅ **[{}]** 작업이 성공적으로 완료되었습니다.",
            persona.display_name()
        );
        if let Some(ref u) = last_usage {
            completion_msg.push('\n');
            completion_msg.push_str(&u.format_summary());
        }
        if let Some(ref ci) = commit_info {
            completion_msg.push_str(&format!(
                "\n📦 **[Git Auto-Commit]** {} ({}개 파일 변경)",
                ci.commit_sha,
                ci.files.len()
            ));
        }
        send_silent_channel_chunks(ctx.http(), t.id, &completion_msg).await;

        let _ = t
            .id
            .edit_thread(ctx.http(), serenity::EditThread::new().archived(true))
            .await;
    }

    let _ = initial_msg
        .edit(
            ctx,
            poise::CreateReply::default()
                .content(format!("✅ **{}** 완료", persona.display_name())),
        )
        .await;

    Ok(())
}
