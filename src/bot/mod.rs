pub mod commands;
pub mod context;
pub mod deliverables;
pub mod handler;
pub mod question_ui;
pub mod routing;
pub mod runner;
pub mod webhook;

use crate::adapters::{AntigravityAdapter, CodexAdapter, OpenCodeAdapter};
use crate::config::Config;
use crate::orchestrator::{
    ActiveTaskTracker, AutoUpdateStatus, ChannelExecutionGate, GitAutoCommitter, SessionManager,
};
use poise::serenity_prelude as serenity;
use std::sync::Arc;
use tokio::sync::RwLock;
pub use webhook::WebhookDelivery;

pub struct Data {
    pub config: Config,
    pub session_mgr: Arc<SessionManager>,
    pub webhook_delivery: Arc<WebhookDelivery>,
    pub agy_adapter: Arc<AntigravityAdapter>,
    pub codex_adapter: Arc<CodexAdapter>,
    pub opencode_adapter: Arc<OpenCodeAdapter>,
    pub channel_gate: Arc<ChannelExecutionGate>,
    pub git_committer: Arc<GitAutoCommitter>,
    pub task_tracker: Arc<ActiveTaskTracker>,
    pub auto_update_status: Arc<RwLock<AutoUpdateStatus>>,
}

impl Data {
    /// 채널에 설정된 특정 에이전트의 모델 오버라이드를 조회합니다.
    pub async fn resolve_model_override(&self, channel_id: u64, agent_key: &str) -> Option<String> {
        self.session_mgr
            .get_agent_model(channel_id, agent_key)
            .await
    }
}

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Context<'a> = poise::Context<'a, Data, Error>;

#[allow(clippy::too_many_arguments)]
pub fn build_framework(
    config: Config,
    session_mgr: Arc<SessionManager>,
    webhook_delivery: Arc<WebhookDelivery>,
    agy_adapter: Arc<AntigravityAdapter>,
    codex_adapter: Arc<CodexAdapter>,
    opencode_adapter: Arc<OpenCodeAdapter>,
    channel_gate: Arc<ChannelExecutionGate>,
    git_committer: Arc<GitAutoCommitter>,
    task_tracker: Arc<ActiveTaskTracker>,
    auto_update_status: Arc<RwLock<AutoUpdateStatus>>,
) -> poise::Framework<Data, Error> {
    poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: vec![
                commands::session(),
                commands::ask(),
                commands::collaborate(),
                commands::broadcast(),
                commands::dispatch(),
                commands::status(),
            ],
            event_handler: |ctx, event, framework, data| {
                Box::pin(handler::event_handler(ctx, event, framework, data))
            },
            // 다중 인스턴스 카테고리/채널 격리 가드 + 사용자/역할 화이트리스트 접근 제어
            command_check: Some(|ctx| {
                Box::pin(async move {
                    let cfg = &ctx.data().config;
                    // 1단계: 카테고리/채널 격리 (미허용 시 타 인스턴스 간섭 방지를 위해 완전 무응답)
                    if !routing::is_channel_allowed(ctx.serenity_context(), ctx.channel_id(), cfg)
                        .await
                    {
                        return Ok(false);
                    }
                    // 2단계: 사용자/역할 화이트리스트 (미허용 시 본인만 보이는 Ephemeral 안내)
                    if routing::is_user_whitelist_enabled(cfg) {
                        let member = ctx.author_member().await;
                        let inline_roles = member.as_deref().map(|m| m.roles.as_slice());
                        if !routing::is_user_allowed(
                            ctx.serenity_context(),
                            ctx.guild_id(),
                            ctx.author().id,
                            inline_roles,
                            cfg,
                        )
                        .await
                        {
                            let _ = ctx
                                .send(
                                    poise::CreateReply::default()
                                        .content(routing::ACCESS_DENIED_MESSAGE)
                                        .ephemeral(true),
                                )
                                .await;
                            return Ok(false);
                        }
                    }
                    Ok(true)
                })
            }),
            // 미허용 카테고리/채널 차단(CommandCheckFailed) 시 Discord에 에러 응답을 보내지 않음 (타 인스턴스 간섭 방지)
            on_error: |error| {
                Box::pin(async move {
                    if let poise::FrameworkError::CommandCheckFailed { error: None, .. } = error {
                        return;
                    }
                    if let Err(e) = poise::builtins::on_error(error).await {
                        tracing::error!("Poise 오류 처리 실패: {}", e);
                    }
                })
            },
            // 일반 @멘션 메시지를 Poise 프리픽스 커맨드로 오인하여 경고 로그를 남기지 않도록 비활성화
            prefix_options: poise::PrefixFrameworkOptions {
                mention_as_prefix: false,
                ..Default::default()
            },
            ..Default::default()
        })
        .setup(|ctx, _ready, framework| {
            Box::pin(async move {
                // 특정 길드 ID가 환경변수에 설정되어 있으면 해당 서버에 0초 즉시 등록
                if let Ok(guild_id_str) = std::env::var("DISCORD_GUILD_ID") {
                    if let Ok(guild_id) = guild_id_str.trim().parse::<u64>() {
                        match poise::builtins::register_in_guild(
                            ctx,
                            &framework.options().commands,
                            serenity::GuildId::new(guild_id),
                        )
                        .await
                        {
                            Ok(_) => {
                                tracing::info!("⚡ [Guild Slash Commands 즉시 등록 완료] Guild ID: {}", guild_id);
                            }
                            Err(e) => {
                                tracing::warn!(
                                    "⚠️ [Guild 커맨드 등록 실패: {}] 서버 ID가 올바른지 확인하거나, 봇 초대 링크(applications.commands 포함)로 서버에 재인증해 주세요.",
                                    e
                                );
                            }
                        }
                    }
                }

                // 슬래시 커맨드를 디스코드 전역(Global)에도 자동 등록
                match poise::builtins::register_globally(ctx, &framework.options().commands).await {
                    Ok(_) => {
                        tracing::info!("✅ [Discord Slash Commands 전역 등록 완료] 총 {}개 커맨드", framework.options().commands.len());
                    }
                    Err(e) => {
                        tracing::warn!("⚠️ [전역 커맨드 등록 경고: {}] 봇 재초대 URL을 브라우저에서 승인해 주세요.", e);
                    }
                }

                Ok(Data {
                    config,
                    session_mgr,
                    webhook_delivery,
                    agy_adapter,
                    codex_adapter,
                    opencode_adapter,
                    channel_gate,
                    git_committer,
                    task_tracker,
                    auto_update_status,
                })
            })
        })
        .build()
}
