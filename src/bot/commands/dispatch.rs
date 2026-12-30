use crate::adapters::ExecutionContext;
use crate::bot::runner;
use crate::bot::webhook::AgentPersona;
use crate::bot::{Context, Error};
use crate::orchestrator::SafetyGuard;

/// 한 번의 명령으로 각 에이전트에게 전담 역할을 명시하여 순차 안전 분담 작업을 발주합니다.
#[poise::command(slash_command)]
pub async fn dispatch(
    ctx: Context<'_>,
    #[description = "🪐 Antigravity에게 맡길 작업 (설계/기획/분석)"] antigravity_task: Option<String>,
    #[description = "⚡ Codex에게 맡길 작업 (구현/테스트/최적화)"] codex_task: Option<String>,
    #[description = "🌊 OpenCode에게 맡길 작업 (보조 구현/리뷰/요약)"] opencode_task: Option<String>,
) -> Result<(), Error> {
    ctx.defer().await?;

    let caller_name = ctx.author().name.clone();
    let mut jobs: Vec<(&'static str, AgentPersona, String)> = Vec::new();

    for (key, persona, task_opt) in [
        ("antigravity", AgentPersona::Antigravity, antigravity_task),
        ("codex", AgentPersona::Codex, codex_task),
        ("opencode", AgentPersona::OpenCode, opencode_task),
    ] {
        if let Some(t) = task_opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            if let Err(reject) = SafetyGuard::validate_prompt(&t, &caller_name) {
                ctx.say(format!("🛑 {} 작업 거절: {}", persona.display_name(), reject))
                    .await?;
                return Ok(());
            }
            jobs.push((key, persona, t));
        }
    }

    if jobs.is_empty() {
        ctx.say("ℹ️ 최소 1개 이상의 에이전트 작업을 입력해 주세요. (antigravity_task / codex_task / opencode_task)")
            .await?;
        return Ok(());
    }

    let channel_id_typed = ctx.channel_id();
    let channel_id = channel_id_typed.get();
    let data = ctx.data();

    let _channel_guard = runner::acquire_channel_lock_with_notice(
        ctx.http(),
        data,
        channel_id_typed,
        "dispatch",
        &caller_name,
    )
    .await;
    let _typing = channel_id_typed.start_typing(&ctx.serenity_context().http);

    let channel_data = data.session_mgr.get_channel_session(channel_id).await;
    let working_dir = channel_data.working_dir.clone();
    let is_thread = runner::is_thread_channel(ctx.http(), channel_id_typed).await;

    let labels = jobs
        .iter()
        .map(|(_, p, _)| p.display_name())
        .collect::<Vec<_>>()
        .join(" ➔ ");

    let status_msg = ctx
        .say(format!(
            "⚙️ **[Task Dispatch]** 파일 충돌 방지를 위해 {} 순서로 안전 실행합니다...",
            labels
        ))
        .await?;

    let (anchor_msg, thread_channel) = if !is_thread {
        runner::create_silent_log_thread(
            ctx.http(),
            channel_id_typed,
            AgentPersona::OrbitalCore,
            &format!("📥 **[분담 작업 발주: {}]**", labels),
        )
        .await
    } else {
        (None, None)
    };

    let mut summary_prompts: Vec<String> = Vec::new();
    let mut last_output = String::new();
    let total = jobs.len();

    for (idx, (agent_key, persona, task_prompt)) in jobs.into_iter().enumerate() {
        let _ = status_msg
            .edit(
                ctx,
                poise::CreateReply::default().content(format!(
                    "⚙️ **[Task Dispatch {}/{}]** {} 작업 진행 중...",
                    idx + 1,
                    total,
                    persona.display_name()
                )),
            )
            .await;

        let p_with_delta = runner::attach_delta_handoff(
            data,
            channel_id,
            agent_key,
            &working_dir,
            &task_prompt,
        )
        .await;
        let exec_ctx = ExecutionContext {
            session_id: data
                .session_mgr
                .get_channel_session(channel_id)
                .await
                .agent_sessions
                .get(agent_key)
                .cloned(),
            working_dir: working_dir.clone(),
            caller_name: caller_name.clone(),
            model_override: data.resolve_model_override(channel_id, agent_key).await,
        };

        let outcome = runner::execute_single_turn(
            ctx.http(),
            data,
            channel_id_typed,
            is_thread,
            thread_channel.as_ref(),
            agent_key,
            &p_with_delta,
            exec_ctx,
        )
        .await;

        let masked = SafetyGuard::mask_secrets(&outcome.output);
        runner::send_response_and_deliverables(
            ctx.http(),
            data,
            channel_id_typed,
            persona,
            &masked,
        )
        .await;

        runner::record_turn_to_ledger(
            data,
            channel_id,
            agent_key,
            &caller_name,
            &working_dir,
            &task_prompt,
            &outcome.output,
            None,
        )
        .await;

        summary_prompts.push(format!("{}: {}", agent_key, task_prompt));
        last_output = outcome.output;
    }

    let commit_info = data
        .git_committer
        .auto_commit(
            &working_dir,
            "dispatch",
            &summary_prompts.join(" | "),
            Some(&last_output),
        )
        .await;

    let mut thread_summary = format!("✅ **[Task Dispatch 완료]** {}", labels);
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
        "-# ✅ ⚙️ **분담 작업 완료** (상세 로그는 스레드 참조)",
    )
    .await;

    let _ = status_msg
        .edit(
            ctx,
            poise::CreateReply::default().content(format!(
                "✅ **[Task Dispatch]** 모든 분담 작업({})이 완수되었습니다.",
                labels
            )),
        )
        .await;
    Ok(())
}
