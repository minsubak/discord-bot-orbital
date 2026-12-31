use crate::adapters::{
    agent_from_emoji, detect_agent_from_message, implemented_agents_display,
    parse_callsign_directive, AgentId, ExecutionContext, TokenUsage,
};
use crate::bot::context;
use crate::bot::question_ui;
use crate::bot::routing;
use crate::bot::runner;
use crate::bot::webhook::{send_channel_chunks, send_silent_channel_chunks, AgentPersona};
use crate::bot::{Data, Error};
use crate::orchestrator::SafetyGuard;
use poise::serenity_prelude as serenity;
use tracing::{debug, error, info};

const MAX_INTERACTIVE_ROUNDS: usize = 5;

pub async fn event_handler(
    ctx: &serenity::Context,
    event: &serenity::FullEvent,
    _framework: poise::FrameworkContext<'_, Data, Error>,
    data: &Data,
) -> Result<(), Error> {
    match event {
        serenity::FullEvent::Message { new_message } => {
            if !new_message.author.bot
                && routing::is_channel_allowed(ctx, new_message.channel_id, &data.config).await
                && routing::is_user_allowed(
                    ctx,
                    new_message.guild_id,
                    new_message.author.id,
                    new_message.member.as_ref().map(|m| m.roles.as_slice()),
                    &data.config,
                )
                .await
            {
                handle_sticky_message(ctx, new_message, data).await?;
            }
        }
        serenity::FullEvent::ReactionAdd { add_reaction } => {
            if routing::is_channel_allowed(ctx, add_reaction.channel_id, &data.config).await {
                if routing::is_user_whitelist_enabled(&data.config) {
                    let Some(uid) = add_reaction.user_id else {
                        return Ok(());
                    };
                    if !routing::is_user_allowed(
                        ctx,
                        add_reaction.guild_id,
                        uid,
                        add_reaction.member.as_ref().map(|m| m.roles.as_slice()),
                        &data.config,
                    )
                    .await
                    {
                        return Ok(());
                    }
                }
                handle_reaction_trigger(ctx, add_reaction, data).await?;
            }
        }
        serenity::FullEvent::Ready { data_about_bot } => {
            info!(
                "🌟 [Orbital Bot 로그인 성공] 계정: {}",
                data_about_bot.user.name
            );
        }
        _ => {}
    }
    Ok(())
}

/// 이모지 리액션(🪐, ⚡, 🌊, 🤝) 추가에 따른 에이전트 퀵 트리거 핸들러
async fn handle_reaction_trigger(
    ctx: &serenity::Context,
    reaction: &serenity::Reaction,
    data: &Data,
) -> Result<(), Error> {
    // 봇 자신의 반응은 무시
    if let Some(user_id) = reaction.user_id {
        if let Ok(bot_user) = ctx.http.get_current_user().await {
            if user_id == bot_user.id {
                return Ok(());
            }
        }
    }

    let emoji_name = reaction.emoji.as_data();
    debug!("🔍 [Reaction 감지] 이모지: {}", emoji_name);

    let (persona, agent_key) = if emoji_name.as_str() == "🤝" {
        (AgentPersona::OrbitalCore, "collaborate")
    } else if let Some(agent_id) = agent_from_emoji(&emoji_name) {
        if !agent_id.spec().implemented {
            let _ = reaction
                .channel_id
                .say(
                    &ctx.http,
                    format!(
                        "ℹ️ **{}** 어댑터는 아직 연동 준비 중입니다. (현재 사용 가능: {})",
                        agent_id.spec().display_name,
                        implemented_agents_display()
                    ),
                )
                .await;
            return Ok(());
        }
        (agent_id.to_persona(), agent_id.key())
    } else {
        return Ok(());
    };

    let channel_id = reaction.channel_id.get();
    let message_id = reaction.message_id;

    let target_msg = match ctx.http.get_message(reaction.channel_id, message_id).await {
        Ok(msg) => msg,
        Err(e) => {
            error!("대상 메시지 조회 실패: {}", e);
            return Ok(());
        }
    };

    let raw_prompt = target_msg.content.trim();
    let prompt = if !raw_prompt.is_empty() {
        raw_prompt.to_string()
    } else if !target_msg.attachments.is_empty() {
        "첨부된 이미지/파일을 분석해 주세요.".to_string()
    } else {
        return Ok(());
    };

    let caller_name = reaction
        .member
        .as_ref()
        .and_then(|m| m.nick.as_ref())
        .or_else(|| reaction.user_id.map(|_| &target_msg.author.name))
        .cloned()
        .unwrap_or_else(|| "User".to_string());

    if let Err(reject) = SafetyGuard::validate_prompt(&prompt, &caller_name) {
        let _ = reaction
            .channel_id
            .say(&ctx.http, format!("🛑 {}", reject))
            .await;
        return Ok(());
    }

    let session_mgr = &data.session_mgr;
    let channel_data = session_mgr.get_channel_session(channel_id).await;
    let working_dir = channel_data.working_dir.clone();

    info!(
        "🎯 [이모지 트리거 가동] 에이전트: {}, 발신자: {}, 채널: {}",
        agent_key, caller_name, channel_id
    );

    let is_thread_channel = runner::is_thread_channel(&ctx.http, reaction.channel_id).await;
    let enriched = context::build_message_context(ctx, &target_msg, &prompt).await;
    let att_note = if enriched.saved_attachments.is_empty() {
        String::new()
    } else {
        format!("\n📎 첨부 {}건 저장됨", enriched.saved_attachments.len())
    };

    if agent_key == "collaborate" {
        let _channel_guard = runner::acquire_channel_lock_with_notice(
            &ctx.http,
            data,
            reaction.channel_id,
            "collaborate",
            &caller_name,
        )
        .await;

        let _ = reaction
            .channel_id
            .say(
                &ctx.http,
                "🤝 **[이모지 트리거: 협업 모드 시작]** Antigravity ➔ Codex 상호 검증",
            )
            .await;

        let (anchor_msg, thread_channel) = if !is_thread_channel {
            runner::create_silent_log_thread(
                &ctx.http,
                reaction.channel_id,
                AgentPersona::OrbitalCore,
                &format!("📥 **[협업 모드 질의 수신]**\n{}{}", prompt, att_note),
            )
            .await
        } else {
            (None, None)
        };

        let typing = reaction.channel_id.start_typing(&ctx.http);

        // 1턴: Antigravity
        let p1 = runner::attach_delta_handoff(
            data,
            channel_id,
            "antigravity",
            &working_dir,
            &enriched.prompt,
        )
        .await;
        let exec_ctx1 = ExecutionContext {
            session_id: channel_data.agent_sessions.get("antigravity").cloned(),
            working_dir: working_dir.clone(),
            caller_name: caller_name.clone(),
            model_override: data.resolve_model_override(channel_id, "antigravity").await,
        };
        let out1 = runner::execute_single_turn(
            &ctx.http,
            data,
            reaction.channel_id,
            is_thread_channel,
            thread_channel.as_ref(),
            "antigravity",
            &p1,
            exec_ctx1,
        )
        .await;
        let out1_masked = SafetyGuard::mask_secrets(&out1.output);
        runner::send_response_and_deliverables(
            &ctx.http,
            data,
            reaction.channel_id,
            AgentPersona::Antigravity,
            &out1_masked,
        )
        .await;
        runner::record_turn_to_ledger(
            data,
            channel_id,
            "antigravity",
            &caller_name,
            &working_dir,
            &prompt,
            &out1.output,
            None,
        )
        .await;

        // 2턴: Codex
        let p2_base = format!(
            "원 질문: {}\n\nAntigravity 분석 산출물:\n{}",
            prompt, out1_masked
        );
        let p2 =
            runner::attach_delta_handoff(data, channel_id, "codex", &working_dir, &p2_base).await;
        let exec_ctx2 = ExecutionContext {
            session_id: channel_data.agent_sessions.get("codex").cloned(),
            working_dir: working_dir.clone(),
            caller_name: caller_name.clone(),
            model_override: data.resolve_model_override(channel_id, "codex").await,
        };
        let out2 = runner::execute_single_turn(
            &ctx.http,
            data,
            reaction.channel_id,
            is_thread_channel,
            thread_channel.as_ref(),
            "codex",
            &p2,
            exec_ctx2,
        )
        .await;
        let out2_masked = SafetyGuard::mask_secrets(&out2.output);
        runner::send_response_and_deliverables(
            &ctx.http,
            data,
            reaction.channel_id,
            AgentPersona::Codex,
            &out2_masked,
        )
        .await;

        drop(typing);

        let commit_info = data
            .git_committer
            .auto_commit(&working_dir, "collaborate", &prompt, Some(&out2.output))
            .await;

        runner::record_turn_to_ledger(
            data,
            channel_id,
            "codex",
            &caller_name,
            &working_dir,
            &prompt,
            &out2.output,
            commit_info.as_ref(),
        )
        .await;

        let mut summary = format!(
            "✅ **[🤝 협업]** Antigravity ➔ Codex 상호 검증 완료 ({})",
            chrono::Local::now().format("%H:%M:%S")
        );
        if let Some(ref ci) = commit_info {
            summary.push_str(&format!(
                "\n📦 **[Git Auto-Commit]** {} ({}개 파일 변경)",
                ci.commit_sha,
                ci.files.len()
            ));
        }
        runner::finish_silent_log_thread(
            &ctx.http,
            anchor_msg,
            thread_channel.as_ref(),
            &summary,
            "-# ✅ 🤝 **협업 완료** (상세 로그는 스레드 참조)",
        )
        .await;
    } else {
        // 단독 에이전트 실행 (대화형 질문 UI 자동 재개 루프 포함)
        let session_id = channel_data.agent_sessions.get(agent_key).cloned();

        let (anchor_msg, thread_channel) = if !is_thread_channel {
            runner::create_silent_log_thread(
                &ctx.http,
                reaction.channel_id,
                persona,
                &format!("📥 **[이모지 트리거 질의]**\n{}{}", prompt, att_note),
            )
            .await
        } else {
            (None, None)
        };

        let prompt_with_handoff = runner::attach_delta_handoff(
            data,
            channel_id,
            agent_key,
            &working_dir,
            &enriched.prompt,
        )
        .await;

        run_interactive_agent_loop(
            ctx,
            data,
            reaction.channel_id,
            is_thread_channel,
            thread_channel.as_ref(),
            anchor_msg,
            persona,
            agent_key,
            session_id,
            &working_dir,
            &prompt,
            &prompt_with_handoff,
            caller_name,
        )
        .await;
    }

    Ok(())
}

/// 상시 감시(Sticky) 모드가 켜진 채널의 일반 메시지 자동 응답 핸들러
async fn handle_sticky_message(
    ctx: &serenity::Context,
    msg: &serenity::Message,
    data: &Data,
) -> Result<(), Error> {
    if msg.author.bot {
        return Ok(());
    }

    let raw_prompt = msg.content.trim();
    if raw_prompt.is_empty() || raw_prompt.starts_with('/') || raw_prompt.starts_with('!') {
        return Ok(());
    }

    let channel_id = msg.channel_id.get();
    let channel_data = data.session_mgr.get_channel_session(channel_id).await;

    // 라우팅 우선순위: 1) 문장 첫머리 콜사인(agy/cdx/oc/cdx!) 2) 봇 말풍선 Reply 자동 라우팅 3) 채널 sticky_agent
    let (agent_key, effective_prompt, route_label) =
        if let Some(dir) = parse_callsign_directive(raw_prompt) {
            if dir.make_sticky {
                let _ = data
                    .session_mgr
                    .set_sticky_agent(channel_id, Some(dir.agent.key().to_string()))
                    .await;
            }

            if !dir.agent.spec().implemented {
                let _ = msg
                    .channel_id
                    .say(
                        &ctx.http,
                        format!(
                            "ℹ️ **{}** 어댑터는 아직 연동 준비 중입니다. (현재 사용 가능: {})",
                            dir.agent.spec().display_name,
                            implemented_agents_display()
                        ),
                    )
                    .await;
                return Ok(());
            }

            if dir.remaining_prompt.is_empty() {
                let _ = msg
                    .channel_id
                    .say(
                        &ctx.http,
                        format!(
                            "📌 상시 감시(Sticky) 에이전트를 **{}**로 전환했습니다.",
                            dir.agent.spec().display_name
                        ),
                    )
                    .await;
                return Ok(());
            }

            let label = if dir.make_sticky {
                "콜사인 Sticky 전환"
            } else {
                "콜사인 1턴 지칭"
            };
            (dir.agent.key().to_string(), dir.remaining_prompt, label)
        } else if let Some(ref referenced) = msg.referenced_message {
            if referenced.author.bot {
                if let Some(replied_agent) =
                    detect_agent_from_message(&referenced.author.name, &referenced.content)
                {
                    if replied_agent.spec().implemented {
                        (
                            replied_agent.key().to_string(),
                            raw_prompt.to_string(),
                            "Reply 자동 라우팅",
                        )
                    } else if let Some(ref sticky) = channel_data.sticky_agent {
                        (sticky.to_lowercase(), raw_prompt.to_string(), "상시 감시")
                    } else {
                        return Ok(());
                    }
                } else if let Some(ref sticky) = channel_data.sticky_agent {
                    (sticky.to_lowercase(), raw_prompt.to_string(), "상시 감시")
                } else {
                    return Ok(());
                }
            } else if let Some(ref sticky) = channel_data.sticky_agent {
                (sticky.to_lowercase(), raw_prompt.to_string(), "상시 감시")
            } else {
                return Ok(());
            }
        } else if let Some(ref sticky) = channel_data.sticky_agent {
            (sticky.to_lowercase(), raw_prompt.to_string(), "상시 감시")
        } else {
            return Ok(());
        };

    let prompt = effective_prompt.as_str();
    let persona = AgentId::from_key(&agent_key)
        .map(|a| a.to_persona())
        .unwrap_or(AgentPersona::Antigravity);

    let caller_name = msg.author.name.clone();
    if let Err(reject) = SafetyGuard::validate_prompt(prompt, &caller_name) {
        let _ = msg
            .channel_id
            .say(&ctx.http, format!("🛑 {}", reject))
            .await;
        return Ok(());
    }

    info!(
        "📌 [{}] 에이전트: {}, 발신자: {}, 채널: {}",
        route_label, agent_key, caller_name, channel_id
    );

    let is_thread_channel = runner::is_thread_channel(&ctx.http, msg.channel_id).await;
    let enriched = context::build_message_context(ctx, msg, prompt).await;
    let att_note = if enriched.saved_attachments.is_empty() {
        String::new()
    } else {
        format!("\n📎 첨부 {}건 저장됨", enriched.saved_attachments.len())
    };

    let (anchor_msg, thread_channel) = if !is_thread_channel {
        runner::create_silent_log_thread(
            &ctx.http,
            msg.channel_id,
            persona,
            &format!("📥 **[{} 질의 수신]**\n{}{}", route_label, prompt, att_note),
        )
        .await
    } else {
        (None, None)
    };

    let prompt_with_handoff = runner::attach_delta_handoff(
        data,
        channel_id,
        &agent_key,
        &channel_data.working_dir,
        &enriched.prompt,
    )
    .await;

    let session_id = channel_data.agent_sessions.get(&agent_key).cloned();
    run_interactive_agent_loop(
        ctx,
        data,
        msg.channel_id,
        is_thread_channel,
        thread_channel.as_ref(),
        anchor_msg,
        persona,
        &agent_key,
        session_id,
        &channel_data.working_dir,
        prompt,
        &prompt_with_handoff,
        caller_name,
    )
    .await;

    Ok(())
}

/// 단일 에이전트 스트리밍 실행 + 대화형 질문 UI(버튼/드롭다운) 응답 시 자동 세션 재개 루프
#[allow(clippy::too_many_arguments)]
async fn run_interactive_agent_loop(
    ctx: &serenity::Context,
    data: &Data,
    channel_id: serenity::ChannelId,
    is_thread_channel: bool,
    thread_channel: Option<&serenity::GuildChannel>,
    anchor_msg: Option<serenity::Message>,
    persona: AgentPersona,
    agent_key: &str,
    initial_session_id: Option<String>,
    working_dir: &str,
    initial_prompt: &str,
    enriched_prompt: &str,
    initial_caller: String,
) {
    let channel_id_num = channel_id.get();
    let mut current_session_id = initial_session_id;
    let mut current_prompt = enriched_prompt.to_string();
    let mut current_caller = initial_caller.clone();
    let mut last_usage: Option<TokenUsage> = None;
    let mut final_output = String::new();
    let mut last_errors: Vec<String> = Vec::new();

    for _round in 0..MAX_INTERACTIVE_ROUNDS {
        let model_override = data.resolve_model_override(channel_id_num, agent_key).await;

        // 동일 채널 동시 수정 충돌 방지 락 획득 (대화형 질문 UI 대기 진입 전 해제)
        let channel_guard = runner::acquire_channel_lock_with_notice(
            &ctx.http,
            data,
            channel_id,
            agent_key,
            &current_caller,
        )
        .await;

        let exec_ctx = ExecutionContext {
            session_id: current_session_id.clone(),
            working_dir: working_dir.to_string(),
            caller_name: current_caller.clone(),
            model_override,
        };

        let typing = channel_id.start_typing(&ctx.http);
        let wrapped_prompt = question_ui::wrap_prompt_with_question_protocol(&current_prompt);
        let outcome = runner::execute_single_turn(
            &ctx.http,
            data,
            channel_id,
            is_thread_channel,
            thread_channel,
            agent_key,
            &wrapped_prompt,
            exec_ctx,
        )
        .await;
        drop(typing);
        drop(channel_guard);

        if outcome.session_id.is_some() {
            current_session_id = outcome.session_id;
        }
        if outcome.usage.is_some() {
            last_usage = outcome.usage;
        }
        last_errors.extend(outcome.errors.iter().cloned());

        let (cleaned_output, question_payload) =
            question_ui::parse_orbital_questions(&outcome.output);
        final_output = cleaned_output.clone();

        let sanitized = SafetyGuard::mask_secrets(&cleaned_output);
        if !sanitized.trim().is_empty() {
            runner::send_response_and_deliverables(
                &ctx.http,
                data,
                channel_id,
                persona,
                &sanitized,
            )
            .await;
        } else if question_payload.is_none() && !outcome.errors.is_empty() {
            let err_summary = SafetyGuard::mask_secrets(&outcome.errors.join("\n"));
            send_channel_chunks(&ctx.http, channel_id, &err_summary).await;
        }

        if let Some(payload) = question_payload {
            if let Some(t) = thread_channel {
                send_silent_channel_chunks(
                    &ctx.http,
                    t.id,
                    &format!(
                        "🤔 **[대화형 질문 UI 전송]** {}개 질문 응답 대기 중",
                        payload.questions.len()
                    ),
                )
                .await;
            }

            if let Some((answer_prompt, responder)) = question_ui::present_and_collect_question(
                ctx,
                channel_id,
                &payload,
                persona.display_name(),
                &data.config,
            )
            .await
            {
                if let Some(t) = thread_channel {
                    send_silent_channel_chunks(
                        &ctx.http,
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

    let commit_info = data
        .git_committer
        .auto_commit(working_dir, agent_key, initial_prompt, Some(&final_output))
        .await;

    runner::record_turn_to_ledger(
        data,
        channel_id_num,
        agent_key,
        &initial_caller,
        working_dir,
        initial_prompt,
        &final_output,
        commit_info.as_ref(),
    )
    .await;

    let failed = final_output.trim().is_empty() && !last_errors.is_empty();
    let mut completion_msg = if failed {
        format!(
            "❌ **[{}]** 작업 실행 중 오류가 발생하여 중단되었습니다.",
            persona.display_name()
        )
    } else {
        format!(
            "✅ **[{}]** 작업이 성공적으로 완료되었습니다.",
            persona.display_name()
        )
    };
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

    let badge = if failed { "❌" } else { "✅" };
    let anchor_summary = format!(
        "-# {} **{}** 완료 (상세 로그는 스레드 참조)",
        badge,
        persona.display_name()
    );
    runner::finish_silent_log_thread(
        &ctx.http,
        anchor_msg,
        thread_channel,
        &completion_msg,
        &anchor_summary,
    )
    .await;
}
