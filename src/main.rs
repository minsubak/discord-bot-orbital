mod adapters;
mod bot;
mod config;
mod orchestrator;
mod version;

use adapters::{AntigravityAdapter, CodexAdapter, OpenCodeAdapter};
use bot::{build_framework, WebhookDelivery};
use config::Config;
use orchestrator::{
    ActiveTaskTracker, AutoUpdater, ChannelExecutionGate, GitAutoCommitter, SessionManager,
};
use poise::serenity_prelude as serenity;
use std::sync::Arc;
use tracing::{error, info};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 0. 오프라인 CLI 인자(--version, -V, version, --help) 우선 처리
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(output) = version::handle_cli_args(&cli_args) {
        println!("{}", output);
        return Ok(());
    }

    // 1. 비동기 로깅 시스템 초기화
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "orbital=info,serenity=warn,poise=info".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    info!("==================================================");
    info!(
        "🚀 Orbital Core v2 - High Performance Rust Engine ({} | commit: {})",
        version::VERSION,
        version::GIT_COMMIT
    );
    info!("==================================================");

    // 2. 환경변수 및 호스트 마운트 검증
    let config = Config::load_from_env().map_err(|e| {
        error!("❌ 설정 로드 실패: {}", e);
        e
    })?;

    // 3. 코어 관리자 및 어댑터 초기화
    let task_tracker = Arc::new(ActiveTaskTracker::new());
    let session_mgr = Arc::new(SessionManager::new(&config.default_workspace).await);
    let webhook_delivery = Arc::new(WebhookDelivery::new(config.discord_webhook_url.clone()));
    let auto_updater = Arc::new(AutoUpdater::new(
        config.auto_update.clone(),
        config.orbital_env.clone(),
        task_tracker.clone(),
        webhook_delivery.clone(),
    ));
    let auto_update_status = auto_updater.status_handle();
    let agy_adapter = Arc::new(AntigravityAdapter::new(
        config.agy_path.to_string_lossy().to_string(),
        config.agy_default_model.clone(),
        task_tracker.clone(),
    ));
    let codex_adapter = Arc::new(CodexAdapter::new(
        config.codex_path.to_string_lossy().to_string(),
        config.codex_default_model.clone(),
        task_tracker.clone(),
    ));
    let opencode_adapter = Arc::new(OpenCodeAdapter::new(
        config.opencode_path.to_string_lossy().to_string(),
        config.opencode_default_model.clone(),
        task_tracker.clone(),
    ));
    let channel_gate = Arc::new(ChannelExecutionGate::new());
    let git_committer = Arc::new(GitAutoCommitter::default());

    // 4. Poise 프레임워크 생성
    let framework = build_framework(
        config.clone(),
        session_mgr,
        webhook_delivery,
        agy_adapter,
        codex_adapter,
        opencode_adapter,
        channel_gate,
        git_committer,
        task_tracker,
        auto_update_status,
    );

    // 5. Serenity 클라이언트 구동
    let intents = serenity::GatewayIntents::non_privileged()
        | serenity::GatewayIntents::MESSAGE_CONTENT
        | serenity::GatewayIntents::GUILD_MESSAGE_REACTIONS;

    let mut client = serenity::ClientBuilder::new(&config.discord_token, intents)
        .framework(framework)
        .await?;

    // 6. 백그라운드 내장 자동 업데이터 기동 (ORBITAL_AUTO_UPDATE=true일 때만 활성)
    auto_updater.spawn(client.shard_manager.clone());

    info!("🌐 디스코드 게이트웨이 연결 시작...");
    client.start().await?;

    Ok(())
}
