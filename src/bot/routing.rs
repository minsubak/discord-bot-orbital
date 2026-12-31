use crate::config::Config;
use poise::serenity_prelude as serenity;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

const CACHE_TTL: Duration = Duration::from_secs(60);

/// 화이트리스트 미허용 사용자가 슬래시 커맨드/질문 UI 버튼에 접근했을 때 반환할 비공개(Ephemeral) 안내 문구
pub const ACCESS_DENIED_MESSAGE: &str =
    "🔒 **접근 권한이 없습니다.** 이 인스턴스의 허용 사용자/역할 화이트리스트에 등록된 인원만 사용할 수 있습니다.";

#[derive(Clone, Debug)]
struct CachedMemberRoles {
    role_ids: Vec<u64>,
    cached_at: Instant,
}

#[derive(Clone, Debug)]
struct CachedChannelInfo {
    parent_channel_id: Option<u64>,
    category_id: Option<u64>,
    category_name: Option<String>,
    cached_at: Instant,
}

#[derive(Clone, Debug)]
struct GuildChannelEntry {
    name_lower: String,
    parent_id: Option<u64>,
}

#[derive(Clone, Debug)]
struct CachedGuildMap {
    channels: HashMap<u64, GuildChannelEntry>,
    cached_at: Instant,
}

static CHANNEL_CACHE: LazyLock<RwLock<HashMap<u64, CachedChannelInfo>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

static GUILD_CHANNELS_CACHE: LazyLock<RwLock<HashMap<u64, CachedGuildMap>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

static MEMBER_ROLES_CACHE: LazyLock<RwLock<HashMap<(u64, u64), CachedMemberRoles>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

/// 사용자/역할 화이트리스트가 하나라도 설정되어 있는지 반환합니다.
pub fn is_user_whitelist_enabled(config: &Config) -> bool {
    !config.allowed_users.is_empty() || !config.allowed_roles.is_empty()
}

/// 순수 설정 기반 사용자·역할 화이트리스트 허용 여부 판별 함수 (단위 테스트 용이)
pub fn evaluate_user_access(config: &Config, user_id: u64, role_ids: &[u64]) -> bool {
    if !is_user_whitelist_enabled(config) {
        return true;
    }
    if config.allowed_users.contains(&user_id) {
        return true;
    }
    role_ids.iter().any(|r| config.allowed_roles.contains(r))
}

/// Discord 사용자가 현재 인스턴스의 ORBITAL_ALLOWED_USERS / ORBITAL_ALLOWED_ROLES 정책에 해당하는지 검사합니다.
/// 이벤트에 역할 목록(`inline_roles`)이 이미 포함되어 있으면 API 호출 없이 즉시 판별하고,
/// 없는 경우(리액션 등)에만 60초 메모리 캐시와 함께 `guild_id.member(...)`를 조회합니다.
pub async fn is_user_allowed(
    ctx: &serenity::Context,
    guild_id: Option<serenity::GuildId>,
    user_id: serenity::UserId,
    inline_roles: Option<&[serenity::RoleId]>,
    config: &Config,
) -> bool {
    if !is_user_whitelist_enabled(config) {
        return true;
    }

    let uid = user_id.get();
    if config.allowed_users.contains(&uid) {
        return true;
    }

    if config.allowed_roles.is_empty() {
        debug!("🚫 [사용자 차단] 허용 사용자 목록 미포함 (user_id: {})", uid);
        return false;
    }

    if let Some(roles) = inline_roles {
        let role_ids: Vec<u64> = roles.iter().map(|r| r.get()).collect();
        let allowed = evaluate_user_access(config, uid, &role_ids);
        if !allowed {
            debug!(
                "🚫 [사용자 차단] 허용 사용자/역할 미포함 (user_id: {}, roles: {:?})",
                uid, role_ids
            );
        }
        return allowed;
    }

    let Some(gid) = guild_id else {
        debug!("🚫 [사용자 차단] DM/길드 외 컨텍스트에서 역할 검증 불가 (user_id: {})", uid);
        return false;
    };

    let cache_key = (gid.get(), uid);
    if let Some(entry) = MEMBER_ROLES_CACHE.read().await.get(&cache_key).cloned() {
        if entry.cached_at.elapsed() < CACHE_TTL {
            let allowed = evaluate_user_access(config, uid, &entry.role_ids);
            if !allowed {
                debug!(
                    "🚫 [사용자 차단(캐시)] user_id: {}, roles: {:?}",
                    uid, entry.role_ids
                );
            }
            return allowed;
        }
    }

    match gid.member(&ctx.http, user_id).await {
        Ok(member) => {
            let role_ids: Vec<u64> = member.roles.iter().map(|r| r.get()).collect();
            MEMBER_ROLES_CACHE.write().await.insert(
                cache_key,
                CachedMemberRoles {
                    role_ids: role_ids.clone(),
                    cached_at: Instant::now(),
                },
            );
            let allowed = evaluate_user_access(config, uid, &role_ids);
            if !allowed {
                debug!(
                    "🚫 [사용자 차단] user_id: {}, roles: {:?}",
                    uid, role_ids
                );
            }
            allowed
        }
        Err(e) => {
            warn!(
                "⚠️ [사용자 역할 조회 실패] guild: {}, user: {}, 오류: {} (캐시 생략, 안전 차단)",
                gid.get(),
                uid,
                e
            );
            false
        }
    }
}

/// 순수 설정 기반 허용 여부 판별 함수 (단위 테스트 용이)
pub fn evaluate_channel_access(
    config: &Config,
    channel_id: u64,
    parent_channel_id: Option<u64>,
    category_id: Option<u64>,
    category_name: Option<&str>,
) -> bool {
    let has_channel_filter = !config.allowed_channels.is_empty();
    let has_category_filter = !config.allowed_categories.is_empty();

    // 필터가 전혀 설정되지 않은 단일 인스턴스 모드에서는 모든 채널 허용
    if !has_channel_filter && !has_category_filter {
        return true;
    }

    // 1. 채널 ID 직접 매칭 (또는 스레드의 부모 채널 ID 매칭)
    if has_channel_filter {
        if config.allowed_channels.contains(&channel_id) {
            return true;
        }
        if let Some(pid) = parent_channel_id {
            if config.allowed_channels.contains(&pid) {
                return true;
            }
        }
    }

    // 2. 카테고리 ID 또는 카테고리명 매칭 (대소문자 무시, 스레드는 부모 채널의 카테고리 상속)
    if has_category_filter {
        if let Some(cat_id) = category_id {
            if config.allowed_categories.contains(&cat_id.to_string()) {
                return true;
            }
        }
        if let Some(cat) = category_name {
            let norm = cat.trim().to_lowercase();
            if !norm.is_empty() && config.allowed_categories.contains(&norm) {
                return true;
            }
        }
    }

    false
}

/// Discord 채널(스레드 포함)이 현재 인스턴스의 ORBITAL_ALLOWED_CHANNELS / ORBITAL_ALLOWED_CATEGORIES
/// 정책에 해당하는지 검사합니다. 60초 메모리 캐시를 사용해 3초 인터랙션 응답 한도를 안전하게 준수합니다.
pub async fn is_channel_allowed(
    ctx: &serenity::Context,
    channel_id: serenity::ChannelId,
    config: &Config,
) -> bool {
    if config.allowed_channels.is_empty() && config.allowed_categories.is_empty() {
        return true;
    }

    let cid = channel_id.get();

    // 1. 채널 ID가 직접 화이트리스트에 있으면 네트워크 호출 없이 즉시 허용
    if config.allowed_channels.contains(&cid) {
        return true;
    }

    // 2. 메모리 캐시 조회
    if let Some(entry) = CHANNEL_CACHE.read().await.get(&cid).cloned() {
        if entry.cached_at.elapsed() < CACHE_TTL {
            let allowed = evaluate_channel_access(
                config,
                cid,
                entry.parent_channel_id,
                entry.category_id,
                entry.category_name.as_deref(),
            );
            if !allowed {
                debug!(
                    "🚫 [라우팅 차단(캐시)] 채널 {} (카테고리: {:?}, ID: {:?}, 허용: {:?})",
                    cid, entry.category_name, entry.category_id, config.allowed_categories
                );
            }
            return allowed;
        }
    }

    // 3. Discord API에서 채널 및 부모 카테고리 메타데이터 조회 (실패 시 None 반환, 오류 미캐시)
    let (parent_channel_id, category_id, category_name) =
        match resolve_channel_meta(ctx, channel_id).await {
            Some(meta) => meta,
            None => {
                warn!(
                    "⚠️ [라우팅 조회 실패] 채널 {} 메타데이터를 조회하지 못했습니다 (캐시 생략).",
                    cid
                );
                return false;
            }
        };

    CHANNEL_CACHE.write().await.insert(
        cid,
        CachedChannelInfo {
            parent_channel_id,
            category_id,
            category_name: category_name.clone(),
            cached_at: Instant::now(),
        },
    );

    let allowed = evaluate_channel_access(
        config,
        cid,
        parent_channel_id,
        category_id,
        category_name.as_deref(),
    );

    if !allowed {
        info!(
            "🚫 [라우팅 차단] 채널 {} (카테고리: {:?}, ID: {:?}, 허용: {:?})",
            cid, category_name, category_id, config.allowed_categories
        );
    }

    allowed
}

/// 길드 전체 채널 목록을 60초 캐시와 함께 조회합니다.
/// 비공개 카테고리에 대해 GET /channels/{category_id}가 403 Forbidden을 반환하는 문제를 회피합니다.
async fn fetch_guild_channel_map(
    ctx: &serenity::Context,
    guild_id: serenity::GuildId,
) -> Option<HashMap<u64, GuildChannelEntry>> {
    let gid = guild_id.get();

    if let Some(entry) = GUILD_CHANNELS_CACHE.read().await.get(&gid).cloned() {
        if entry.cached_at.elapsed() < CACHE_TTL {
            return Some(entry.channels);
        }
    }

    match guild_id.channels(&ctx.http).await {
        Ok(channels) => {
            let map: HashMap<u64, GuildChannelEntry> = channels
                .into_iter()
                .map(|(id, ch)| {
                    (
                        id.get(),
                        GuildChannelEntry {
                            name_lower: ch.name.to_lowercase(),
                            parent_id: ch.parent_id.map(|p| p.get()),
                        },
                    )
                })
                .collect();

            GUILD_CHANNELS_CACHE.write().await.insert(
                gid,
                CachedGuildMap {
                    channels: map.clone(),
                    cached_at: Instant::now(),
                },
            );

            Some(map)
        }
        Err(e) => {
            warn!(
                "⚠️ [라우팅] 길드 {} 채널 목록 조회 실패 (캐시 생략): {}",
                gid, e
            );
            None
        }
    }
}

async fn resolve_channel_meta(
    ctx: &serenity::Context,
    channel_id: serenity::ChannelId,
) -> Option<(Option<u64>, Option<u64>, Option<String>)> {
    let channel = channel_id.to_channel(&ctx.http).await.ok()?;
    let guild_channel = channel.guild()?;

    let guild_map = fetch_guild_channel_map(ctx, guild_channel.guild_id).await;

    let is_thread = matches!(
        guild_channel.kind,
        serenity::ChannelType::PublicThread
            | serenity::ChannelType::PrivateThread
            | serenity::ChannelType::NewsThread
    );

    let (parent_channel_id, category_id) = if is_thread {
        let parent_id = guild_channel.parent_id.map(|id| id.get());
        let parent_cat_id = if let Some(pid) = parent_id {
            guild_map
                .as_ref()
                .and_then(|m| m.get(&pid).and_then(|e| e.parent_id))
                .or(match guild_channel.parent_id {
                    Some(pid_typed) => pid_typed
                        .to_channel(&ctx.http)
                        .await
                        .ok()
                        .and_then(|c| c.guild())
                        .and_then(|gc| gc.parent_id.map(|p| p.get())),
                    None => None,
                })
        } else {
            None
        };
        (parent_id, parent_cat_id)
    } else {
        (None, guild_channel.parent_id.map(|p| p.get()))
    };

    // 1순위: 길드 채널 목록 캐시에서 카테고리명 조회 (비공개 카테고리 403 회피)
    // 2순위: 단건 채널 조회 폴백
    let category_name = if let Some(cat_id) = category_id {
        if let Some(name) = guild_map
            .as_ref()
            .and_then(|m| m.get(&cat_id).map(|e| e.name_lower.clone()))
        {
            Some(name)
        } else {
            serenity::ChannelId::new(cat_id)
                .to_channel(&ctx.http)
                .await
                .ok()
                .and_then(|c| c.guild())
                .map(|gc| gc.name.to_lowercase())
        }
    } else {
        None
    };

    Some((parent_channel_id, category_id, category_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn mock_config(channels: &[u64], categories: &[&str]) -> Config {
        Config {
            discord_token: "test".to_string(),
            discord_webhook_url: None,
            default_workspace: PathBuf::from("/tmp"),
            agy_path: PathBuf::from("/usr/local/bin/agy"),
            agy_default_model: None,
            codex_path: PathBuf::from("/usr/bin/codex"),
            codex_default_model: None,
            opencode_path: PathBuf::from("/usr/local/bin/opencode"),
            opencode_default_model: None,
            gemini_dir: PathBuf::from("/tmp/.gemini"),
            codex_dir: PathBuf::from("/tmp/.codex"),
            orbital_env: "test".to_string(),
            allowed_channels: channels.iter().copied().collect::<HashSet<_>>(),
            allowed_categories: categories
                .iter()
                .map(|s| s.to_lowercase())
                .collect::<HashSet<_>>(),
            allowed_users: HashSet::new(),
            allowed_roles: HashSet::new(),
            cli_timeout_secs: 600,
            max_relay_depth: 3,
            enable_deliverables: true,
            auto_update: crate::config::AutoUpdateConfig::default(),
        }
    }

    #[test]
    fn test_allows_all_when_unconfigured() {
        let cfg = mock_config(&[], &[]);
        assert!(evaluate_channel_access(
            &cfg,
            123,
            None,
            Some(456),
            Some("anything")
        ));
        assert!(evaluate_channel_access(&cfg, 123, None, None, None));
    }

    #[test]
    fn test_category_isolation() {
        let cfg_dev = mock_config(&[], &["team-dev"]);
        let cfg_pve = mock_config(&[], &["infra-ops"]);

        assert!(evaluate_channel_access(
            &cfg_dev,
            1001,
            None,
            Some(1000000000000000001),
            Some("Team-Dev")
        ));
        assert!(!evaluate_channel_access(
            &cfg_pve,
            1001,
            None,
            Some(1000000000000000001),
            Some("Team-Dev")
        ));
        assert!(evaluate_channel_access(
            &cfg_pve,
            2002,
            Some(2001),
            Some(1000000000000000002),
            Some("infra-ops")
        ));
        assert!(!evaluate_channel_access(
            &cfg_dev,
            3003,
            None,
            None,
            None
        ));
    }

    #[test]
    fn test_category_id_matching() {
        let cfg = mock_config(&[], &["1000000000000000003"]);
        assert!(evaluate_channel_access(
            &cfg,
            1000000000000000004,
            None,
            Some(1000000000000000003),
            None
        ));
        assert!(!evaluate_channel_access(
            &cfg,
            1000000000000000005,
            None,
            Some(1000000000000000002),
            Some("infra-ops")
        ));
    }

    #[test]
    fn test_homelab_and_pve_categories_match() {
        let cfg_homelab = mock_config(&[], &["team-homelab"]);
        let cfg_pve = mock_config(&[], &["infra-ops"]);

        assert!(evaluate_channel_access(
            &cfg_homelab,
            1000000000000000004,
            None,
            Some(1000000000000000003),
            Some("team-homelab")
        ));
        assert!(!evaluate_channel_access(
            &cfg_homelab,
            1000000000000000005,
            None,
            Some(1000000000000000002),
            Some("infra-ops")
        ));
        assert!(evaluate_channel_access(
            &cfg_pve,
            1000000000000000005,
            None,
            Some(1000000000000000002),
            Some("infra-ops")
        ));
        assert!(!evaluate_channel_access(
            &cfg_pve,
            1000000000000000004,
            None,
            Some(1000000000000000003),
            Some("team-homelab")
        ));
    }

    #[test]
    fn test_thread_inherits_parent_channel_allowlist() {
        let cfg = mock_config(&[9999], &[]);
        assert!(evaluate_channel_access(&cfg, 9999, None, None, None));
        assert!(evaluate_channel_access(&cfg, 8888, Some(9999), None, None));
        assert!(!evaluate_channel_access(&cfg, 8888, Some(7777), None, None));
    }

    #[test]
    fn test_user_whitelist_disabled_allows_everyone() {
        let cfg = mock_config(&[], &[]);
        assert!(!is_user_whitelist_enabled(&cfg));
        assert!(evaluate_user_access(&cfg, 101, &[]));
        assert!(evaluate_user_access(&cfg, 202, &[999]));
    }

    #[test]
    fn test_user_whitelist_allows_listed_user_id_only() {
        let mut cfg = mock_config(&[], &[]);
        cfg.allowed_users.insert(111);
        assert!(is_user_whitelist_enabled(&cfg));
        assert!(evaluate_user_access(&cfg, 111, &[]));
        assert!(!evaluate_user_access(&cfg, 222, &[999]));
    }

    #[test]
    fn test_user_whitelist_allows_listed_role_id() {
        let mut cfg = mock_config(&[], &[]);
        cfg.allowed_roles.insert(500);
        assert!(is_user_whitelist_enabled(&cfg));
        assert!(evaluate_user_access(&cfg, 222, &[100, 500]));
        assert!(!evaluate_user_access(&cfg, 222, &[100, 200]));
        assert!(!evaluate_user_access(&cfg, 222, &[]));
    }

    #[test]
    fn test_user_whitelist_user_or_role_union() {
        let mut cfg = mock_config(&[], &[]);
        cfg.allowed_users.insert(111);
        cfg.allowed_roles.insert(500);
        assert!(evaluate_user_access(&cfg, 111, &[]));
        assert!(evaluate_user_access(&cfg, 222, &[500]));
        assert!(!evaluate_user_access(&cfg, 333, &[600]));
    }
}
