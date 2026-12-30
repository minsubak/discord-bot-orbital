use crate::adapters::ExecutionContext;
use crate::bot::commands::session::AgentChoice;
use crate::bot::runner;
use crate::bot::webhook::AgentPersona;
use crate::bot::{Context, Error};
use crate::orchestrator::SafetyGuard;

#[derive(poise::ChoiceParameter, Clone, Copy, Debug)]
pub enum CollaborateMode {
    #[name = "🔍 Peer Review (설계/코드 ➔ 리뷰/테스트)"]
    PeerReview,
    #[name = "⚖️ Debate (기술 분석 토론 및 비교)"]
    Debate,
    #[name = "🏃 Relay (기획/설계 ➔ 정밀 구현)"]
    Relay,
}

/// 두 에이전트 간 협업 및 상호 리뷰/토론을 실행합니다.
#[poise::command(slash_command)]
pub async fn collaborate(
    ctx: Context<'_>,
    #[description = "협업 작업 지시 또는 토론 주제"] prompt: String,
    #[description = "협업 진행 모드"] mode: Option<CollaborateMode>,
    #[description = "1턴 담당 에이전트 (기본: Antigravity)"] first_agent: Option<AgentChoice>,
    #[description = "2턴 담당 에이전트 (기본: Codex)"] second_agent: Option<AgentChoice>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let caller_name = ctx.author().name.clone();
    if let Err(reject_reason) = SafetyGuard::validate_prompt(&prompt, &caller_name) {
        ctx.say(reject_reason).await?;
        return Ok(());
    }

    let first = first_agent.unwrap_or(AgentChoice::Antigravity);
    let second = second_agent.unwrap_or(AgentChoice::Codex);
    let selected_mode = mode.unwrap_or(CollaborateMode::PeerReview);

    // 1/2턴 전환 중 자동 재기동이 끼어들지 않도록 협업 전체 구간 보호
    let _collab_guard = ctx.data().task_tracker.acquire();
    let channel_id_typed = ctx.channel_id();
    let channel_id = channel_id_typed.get();
    let data = ctx.data();

    let _channel_guard = runner::acquire_channel_lock_with_notice(
        ctx.http(),
        data,
        channel_id_typed,
        "collaborate",
        &caller_name,
    )
    .await;
    let _typing = channel_id_typed.start_typing(&ctx.serenity_context().http);

    let channel_data = data.session_mgr.get_channel_session(channel_id).await;
    let working_dir = channel_data.working_dir.clone();
    let is_thread = runner::is_thread_channel(ctx.http(), channel_id_typed).await;

    let status_msg = ctx
        .say(format!(
            "🤝 **[Multi-Agent Collaborate]** {:?}: {} ➔ {} 가동 시작...",
            selected_mode,
            first.display_name(),
            second.display_name()
        ))
        .await?;

    let (anchor_msg, thread_channel) = if !is_thread {
        runner::create_silent_log_thread(
            ctx.http(),
            channel_id_typed,
            AgentPersona::OrbitalCore,
            &format!(
                "📥 **[협업 {:?}: {} ➔ {}]**\n{}",
                selected_mode,
                first.display_name(),
                second.display_name(),
                prompt
            ),
        )
        .await
    } else {
        (None, None)
    };

    // 1턴 프롬프트 구성
    let p1_base = match selected_mode {
        CollaborateMode::PeerReview => format!(
            "[1차 작업 요청]\n{}\n\n다음 에이전트({})가 즉시 리뷰하고 테스트할 수 있도록 핵심 산출물을 명확히 제시해주세요.",
            prompt,
            second.display_name()
        ),
        CollaborateMode::Debate | CollaborateMode::Relay => prompt.clone(),
    };
    let p1 = runner::attach_delta_handoff(data, channel_id, first.key(), &working_dir, &p1_base)
        .await;

    let _ = status_msg
        .edit(
            ctx,
            poise::CreateReply::default().content(format!(
                "{} **[1/2턴]** 1차 분석/설계 진행 중...",
                first.display_name()
            )),
        )
        .await;

    let exec_ctx1 = ExecutionContext {
        session_id: channel_data.agent_sessions.get(first.key()).cloned(),
        working_dir: working_dir.clone(),
        caller_name: caller_name.clone(),
        model_override: data.resolve_model_override(channel_id, first.key()).await,
    };
    let out1 = runner::execute_single_turn(
        ctx.http(),
        data,
        channel_id_typed,
        is_thread,
        thread_channel.as_ref(),
        first.key(),
        &p1,
        exec_ctx1,
    )
    .await;
    let out1_masked = SafetyGuard::mask_secrets(&out1.output);
    runner::send_response_and_deliverables(
        ctx.http(),
        data,
        channel_id_typed,
        first.persona(),
        &out1_masked,
    )
    .await;
    runner::record_turn_to_ledger(
        data,
        channel_id,
        first.key(),
        &caller_name,
        &working_dir,
        &prompt,
        &out1.output,
        None,
    )
    .await;

    // 2턴 프롬프트 구성
    let p2_base = match selected_mode {
        CollaborateMode::PeerReview => format!(
            "[코드 리뷰 및 테스트 검증 요청]\n사용자 원본 요청: {}\n\n직전 {} 작업 결과:\n{}\n\n위 내용에 대해 엣지 케이스 점검, 엄밀한 코드 검토 및 단위 테스트 코드를 작성해주세요.",
            prompt,
            first.display_name(),
            out1_masked
        ),
        CollaborateMode::Debate => format!(
            "[토론 교차 검토 요청]\n주제: {}\n\n직전 {} 의견:\n{}\n\n장단점과 대안을 비교하고 보완 의견을 제시해주세요.",
            prompt,
            first.display_name(),
            out1_masked
        ),
        CollaborateMode::Relay => format!(
            "[릴레이 구현 요청]\n주제: {}\n\n직전 {} 설계:\n{}\n\n위 설계를 바탕으로 정밀 구현을 진행해주세요.",
            prompt,
            first.display_name(),
            out1_masked
        ),
    };
    let p2 = runner::attach_delta_handoff(data, channel_id, second.key(), &working_dir, &p2_base)
        .await;

    let _ = status_msg
        .edit(
            ctx,
            poise::CreateReply::default().content(format!(
                "{} **[2/2턴]** 직전 {} 산출물 이어받아 진행 중...",
                second.display_name(),
                first.display_name()
            )),
        )
        .await;

    let exec_ctx2 = ExecutionContext {
        session_id: channel_data.agent_sessions.get(second.key()).cloned(),
        working_dir: working_dir.clone(),
        caller_name: caller_name.clone(),
        model_override: data.resolve_model_override(channel_id, second.key()).await,
    };
    let out2 = runner::execute_single_turn(
        ctx.http(),
        data,
        channel_id_typed,
        is_thread,
        thread_channel.as_ref(),
        second.key(),
        &p2,
        exec_ctx2,
    )
    .await;
    let out2_masked = SafetyGuard::mask_secrets(&out2.output);
    runner::send_response_and_deliverables(
        ctx.http(),
        data,
        channel_id_typed,
        second.persona(),
        &out2_masked,
    )
    .await;

    let commit_info = data
        .git_committer
        .auto_commit(&working_dir, "collaborate", &prompt, Some(&out2.output))
        .await;

    runner::record_turn_to_ledger(
        data,
        channel_id,
        second.key(),
        &caller_name,
        &working_dir,
        &prompt,
        &out2.output,
        commit_info.as_ref(),
    )
    .await;

    let mut thread_summary = format!(
        "✅ **[협업 완료]** {:?}: {} ➔ {}",
        selected_mode,
        first.display_name(),
        second.display_name()
    );
    if let Some(ref ci) = commit_info {
        thread_summary.push_str(&format!(
            "\n📦 **[Git Auto-Commit]** {} ({}개 파일 변경)",
            ci.commit_sha,
            ci.files.len()
        ));
    }
    runner::finish_silent_log_thread(
        ctx.http(),
        anchor_msg,
        thread_channel.as_ref(),
        &thread_summary,
        "-# ✅ 🤝 **협업 완료** (상세 로그는 스레드 참조)",
    )
    .await;

    let _ = status_msg
        .edit(
            ctx,
            poise::CreateReply::default().content(format!(
                "✅ **[협업 완료]** {} ➔ {} ({:?})",
                first.display_name(),
                second.display_name(),
                selected_mode
            )),
        )
        .await;

    Ok(())
}
