use crate::adapters::ExecutionContext;
use crate::bot::runner;
use crate::bot::webhook::AgentPersona;
use crate::bot::{Context, Error};
use crate::orchestrator::SafetyGuard;
use futures::future::join_all;

/// 모든 AI 에이전트에게 동일한 질문을 동시에 전송하여 읽기 전용 교차 검증 답변을 수신합니다.
#[poise::command(slash_command)]
pub async fn broadcast(
    ctx: Context<'_>,
    #[description = "모든 에이전트에게 동시에 전송할 프롬프트"] prompt: String,
    #[description = "OpenCode 포함 여부 (생략 시 모델 설정 시 자동 포함)"] include_opencode: Option<bool>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let caller_name = ctx.author().name.clone();
    if let Err(reject_reason) = SafetyGuard::validate_prompt(&prompt, &caller_name) {
        ctx.say(reject_reason).await?;
        return Ok(());
    }

    let channel_id_typed = ctx.channel_id();
    let channel_id = channel_id_typed.get();
    let data = ctx.data();

    let _channel_guard = runner::acquire_channel_lock_with_notice(
        ctx.http(),
        data,
        channel_id_typed,
        "broadcast",
        &caller_name,
    )
    .await;
    let _typing = channel_id_typed.start_typing(&ctx.serenity_context().http);

    let channel_data = data.session_mgr.get_channel_session(channel_id).await;
    let working_dir = channel_data.working_dir.clone();
    let is_thread = runner::is_thread_channel(ctx.http(), channel_id_typed).await;

    let mut targets: Vec<(&'static str, AgentPersona)> = vec![
        ("antigravity", AgentPersona::Antigravity),
        ("codex", AgentPersona::Codex),
    ];

    let oc_model_configured = channel_data.agent_models.contains_key("opencode")
        || data.config.opencode_default_model.is_some();
    let use_opencode = include_opencode
        .unwrap_or_else(|| data.config.opencode_path.is_file() && oc_model_configured);
    if use_opencode {
        targets.push(("opencode", AgentPersona::OpenCode));
    }

    let target_labels = targets
        .iter()
        .map(|(_, p)| p.display_name())
        .collect::<Vec<_>>()
        .join(", ");

    let status_msg = ctx
        .say(format!(
            "📡 **[Parallel Broadcast]** {}에게 동시 교차 검증 질의를 발송했습니다...",
            target_labels
        ))
        .await?;

    let (anchor_msg, thread_channel) = if !is_thread {
        runner::create_silent_log_thread(
            ctx.http(),
            channel_id_typed,
            AgentPersona::OrbitalCore,
            &format!("📥 **[병렬 교차 검증: {}]**\n{}", target_labels, prompt),
        )
        .await
    } else {
        (None, None)
    };

    // 병렬 실행 시 워크스페이스 파일 수정 충돌을 방지하는 읽기 전용 안내 주입
    let guarded_prompt = format!(
        "[Parallel Broadcast 교차 검증 모드: 워크스페이스 파일 수정 금지, 분석 및 의견만 답변]\n\n{}",
        prompt
    );

    let futs = targets.iter().map(|&(agent_key, persona)| {
        let http = ctx.http();
        let thread_ref = thread_channel.as_ref();
        let wd = working_dir.clone();
        let caller = caller_name.clone();
        let base_prompt = guarded_prompt.clone();
        let raw_req = prompt.clone();
        let sess = channel_data.agent_sessions.get(agent_key).cloned();

        async move {
            let p_with_delta =
                runner::attach_delta_handoff(data, channel_id, agent_key, &wd, &base_prompt).await;
            let exec_ctx = ExecutionContext {
                session_id: sess,
                working_dir: wd.clone(),
                caller_name: caller.clone(),
                model_override: data.resolve_model_override(channel_id, agent_key).await,
            };
            let outcome = runner::execute_single_turn(
                http,
                data,
                channel_id_typed,
                is_thread,
                thread_ref,
                agent_key,
                &p_with_delta,
                exec_ctx,
            )
            .await;
            let masked = SafetyGuard::mask_secrets(&outcome.output);
            runner::send_response_and_deliverables(http, data, channel_id_typed, persona, &masked)
                .await;
            runner::record_turn_to_ledger(
                data,
                channel_id,
                agent_key,
                &caller,
                &wd,
                &raw_req,
                &outcome.output,
                None,
            )
            .await;
        }
    });

    join_all(futs).await;

    runner::finish_silent_log_thread(
        ctx.http(),
        anchor_msg,
        thread_channel.as_ref(),
        &format!("✅ **[Parallel Broadcast 완료]** 대상: {}", target_labels),
        "-# ✅ 📡 **병렬 교차 검증 완료** (상세 로그는 스레드 참조)",
    )
    .await;

    let _ = status_msg
        .edit(
            ctx,
            poise::CreateReply::default().content(format!(
                "✅ **[Parallel Broadcast]** {} 동시 응답이 완료되었습니다.",
                target_labels
            )),
        )
        .await;
    Ok(())
}
