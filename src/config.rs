use anyhow::{Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct AutoUpdateConfig {
    pub enabled: bool,
    pub interval_secs: u64,
    pub remote: String,
    pub branch: String,
    pub repo_dir: Option<PathBuf>,
    pub cargo_path: PathBuf,
    pub build_jobs: Option<u32>,
    pub notify_webhook: bool,
    pub exit_code: i32,
}

impl Default for AutoUpdateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_secs: 300,
            remote: "origin".to_string(),
            branch: "main".to_string(),
            repo_dir: None,
            cargo_path: PathBuf::from("cargo"),
            build_jobs: Some(2),
            notify_webhook: true,
            exit_code: 0,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct Config {
    pub discord_token: String,
    pub discord_webhook_url: Option<String>,
    pub default_workspace: PathBuf,
    pub agy_path: PathBuf,
    pub agy_default_model: Option<String>,
    pub codex_path: PathBuf,
    pub codex_default_model: Option<String>,
    pub opencode_path: PathBuf,
    pub opencode_default_model: Option<String>,
    pub gemini_dir: PathBuf,
    pub codex_dir: PathBuf,
    pub orbital_env: String,
    pub allowed_channels: HashSet<u64>,
    pub allowed_categories: HashSet<String>,
    pub allowed_users: HashSet<u64>,
    pub allowed_roles: HashSet<u64>,
    pub cli_timeout_secs: u64,
    pub max_relay_depth: usize,
    pub enable_deliverables: bool,
    pub auto_update: AutoUpdateConfig,
}

impl Config {
    pub fn load_from_env() -> Result<Self> {
        // .env 파일이 존재하면 로드
        let _ = dotenvy::dotenv();

        let discord_token = non_empty_env("DISCORD_TOKEN")
            .or_else(|| non_empty_env("DISCORD_ANTIGRAVITY_TOKEN"))
            .or_else(|| non_empty_env("DISCORD_BOT_TOKEN"))
            .context(
                "DISCORD_TOKEN (또는 DISCORD_ANTIGRAVITY_TOKEN) 환경변수가 설정되지 않았습니다.",
            )?;

        let discord_webhook_url = non_empty_env("DISCORD_WEBHOOK_URL");

        let default_workspace = PathBuf::from(
            non_empty_env("DEFAULT_WORKSPACE")
                .unwrap_or_else(|| "/workspace/discord-bot-orbital".to_string()),
        );

        let agy_path = PathBuf::from(
            non_empty_env("AGY_PATH").unwrap_or_else(|| "/usr/local/bin/agy".to_string()),
        );
        let agy_default_model = non_empty_env("AGY_MODEL");

        let codex_path = PathBuf::from(
            non_empty_env("CODEX_PATH").unwrap_or_else(|| "/usr/bin/codex".to_string()),
        );
        let codex_default_model = non_empty_env("CODEX_MODEL");

        let opencode_path = PathBuf::from(
            non_empty_env("OPENCODE_PATH").unwrap_or_else(|| "/usr/local/bin/opencode".to_string()),
        );
        let opencode_default_model = non_empty_env("OPENCODE_MODEL");

        let home_dir = non_empty_env("HOME").unwrap_or_else(|| "/root".to_string());
        let gemini_dir = PathBuf::from(format!("{}/.gemini", home_dir));
        let codex_dir = PathBuf::from(format!("{}/.codex", home_dir));

        let orbital_env = non_empty_env("ORBITAL_ENV").unwrap_or_else(|| "homelab".to_string());

        let allowed_channels =
            parse_u64_set(&std::env::var("ORBITAL_ALLOWED_CHANNELS").unwrap_or_default());

        let allowed_categories: HashSet<String> = std::env::var("ORBITAL_ALLOWED_CATEGORIES")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let allowed_users =
            parse_u64_set(&std::env::var("ORBITAL_ALLOWED_USERS").unwrap_or_default());

        let allowed_roles =
            parse_u64_set(&std::env::var("ORBITAL_ALLOWED_ROLES").unwrap_or_default());

        let cli_timeout_secs = std::env::var("CLI_TIMEOUT_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(600);

        let max_relay_depth = std::env::var("MAX_RELAY_DEPTH")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3);

        let enable_deliverables = std::env::var("ENABLE_DELIVERABLE_ATTACHMENTS")
            .map(|s| s.to_lowercase() == "true" || s == "1")
            .unwrap_or(true);

        let auto_update = AutoUpdateConfig {
            enabled: parse_bool_env("ORBITAL_AUTO_UPDATE", false),
            interval_secs: std::env::var("ORBITAL_AUTO_UPDATE_INTERVAL_SECS")
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(300)
                .max(30),
            remote: non_empty_env("ORBITAL_AUTO_UPDATE_REMOTE")
                .unwrap_or_else(|| "origin".to_string()),
            branch: non_empty_env("ORBITAL_AUTO_UPDATE_BRANCH")
                .unwrap_or_else(|| "main".to_string()),
            repo_dir: non_empty_env("ORBITAL_REPO_DIR").map(PathBuf::from),
            cargo_path: resolve_cargo_path(&home_dir),
            build_jobs: match std::env::var("ORBITAL_AUTO_UPDATE_BUILD_JOBS")
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
            {
                Some(0) => None,
                Some(n) => Some(n),
                None => Some(2),
            },
            notify_webhook: parse_bool_env("ORBITAL_AUTO_UPDATE_NOTIFY", true),
            exit_code: std::env::var("ORBITAL_AUTO_UPDATE_EXIT_CODE")
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .unwrap_or(0),
        };

        let config = Self {
            discord_token,
            discord_webhook_url,
            default_workspace,
            agy_path,
            agy_default_model,
            codex_path,
            codex_default_model,
            opencode_path,
            opencode_default_model,
            gemini_dir,
            codex_dir,
            orbital_env,
            allowed_channels,
            allowed_categories,
            allowed_users,
            allowed_roles,
            cli_timeout_secs,
            max_relay_depth,
            enable_deliverables,
            auto_update,
        };

        config.validate_host_mounts();
        Ok(config)
    }

    /// 에이전트 키(`antigravity`, `codex`, `opencode`)에 대응하는 환경변수 기본 모델을 반환합니다.
    pub fn default_model_for(&self, agent_key: &str) -> Option<&str> {
        match agent_key.trim().to_lowercase().as_str() {
            "antigravity" => self.agy_default_model.as_deref(),
            "codex" => self.codex_default_model.as_deref(),
            "opencode" => self.opencode_default_model.as_deref(),
            _ => None,
        }
    }

    /// 호스트 볼륨 마운트 및 핵심 시스템 경로 검증
    pub fn validate_host_mounts(&self) {
        info!("==================================================");
        info!("🔍 Orbital Core v2 - 호스트 볼륨 마운트 상태 점검");
        info!("==================================================");

        // 1. 작업 공간(Workspace) 검증
        if self.default_workspace.is_dir() {
            info!(
                "  ✓ [Workspace] 호스트 작업 디렉토리 마운트 정상: {:?}",
                self.default_workspace
            );
        } else {
            warn!(
                "  ⚠️ [Workspace] 디렉토리를 찾을 수 없습니다: {:?}",
                self.default_workspace
            );
        }

        // 2. Antigravity 바이너리 검증
        if is_executable(&self.agy_path) {
            info!(
                "  ✓ [AGY CLI] 호스트 바이너리 정상 확인: {:?} (기본 모델: {:?})",
                self.agy_path, self.agy_default_model
            );
        } else {
            warn!(
                "  ⚠️ [AGY CLI] 바이너리가 존재하지 않거나 실행 권한이 없습니다: {:?}",
                self.agy_path
            );
        }

        // 3. Codex 바이너리 검증
        if is_executable(&self.codex_path) {
            info!(
                "  ✓ [CODEX CLI] 호스트 바이너리 정상 확인: {:?} (기본 모델: {:?})",
                self.codex_path, self.codex_default_model
            );
        } else {
            info!(
                "  ℹ️ [CODEX CLI] 바이너리 경로: {:?} (설치 필요 시 연동 예정)",
                self.codex_path
            );
        }

        // 3-1. OpenCode 바이너리 검증
        if is_executable(&self.opencode_path) {
            info!(
                "  ✓ [OPENCODE CLI] 호스트 바이너리 정상 확인: {:?} (기본 모델: {:?})",
                self.opencode_path, self.opencode_default_model
            );
        } else {
            info!(
                "  ℹ️ [OPENCODE CLI] 바이너리 경로: {:?} (설치 필요 시 연동 예정)",
                self.opencode_path
            );
        }

        // 4. 세션 디렉토리 검증
        if self.gemini_dir.is_dir() {
            info!(
                "  ✓ [Gemini Session] 호스트 세션 디렉토리 마운트 정상: {:?}",
                self.gemini_dir
            );
        } else {
            warn!(
                "  ⚠️ [Gemini Session] 세션 디렉토리가 없습니다: {:?}",
                self.gemini_dir
            );
        }

        if self.codex_dir.is_dir() {
            info!(
                "  ✓ [Codex Session] 호스트 설정 디렉토리 마운트 정상: {:?}",
                self.codex_dir
            );
        } else {
            info!("  ℹ️ [Codex Session] 디렉토리 경로: {:?}", self.codex_dir);
        }

        if !self.allowed_categories.is_empty() || !self.allowed_channels.is_empty() {
            info!(
                "  ✓ [Routing Guard] 환경: {}, 허용 카테고리: {:?}, 허용 채널: {:?}",
                self.orbital_env, self.allowed_categories, self.allowed_channels
            );
        } else {
            info!(
                "  ℹ️ [Routing Guard] 환경: {}, 카테고리/채널 필터 없음 (전체 채널 허용)",
                self.orbital_env
            );
        }

        if !self.allowed_users.is_empty() || !self.allowed_roles.is_empty() {
            info!(
                "  ✓ [User Guard] 화이트리스트 활성화 (허용 사용자: {}명, 허용 역할: {}개)",
                self.allowed_users.len(),
                self.allowed_roles.len()
            );
        } else {
            info!("  ℹ️ [User Guard] 사용자 화이트리스트 미설정 (전체 사용자 허용)");
        }

        if self.auto_update.enabled {
            info!(
                "  ✓ [Auto Updater] 활성화 (대상: {}/{}, 주기: {}s, jobs: {:?}, cargo: {:?})",
                self.auto_update.remote,
                self.auto_update.branch,
                self.auto_update.interval_secs,
                self.auto_update.build_jobs,
                self.auto_update.cargo_path
            );
        } else {
            info!(
                "  ℹ️ [Auto Updater] 비활성화 (ORBITAL_AUTO_UPDATE=true 설정 시 활성화, cargo: {:?})",
                self.auto_update.cargo_path
            );
        }

        info!("==================================================");
    }
}

fn parse_u64_set(raw: &str) -> HashSet<u64> {
    raw.split(',')
        .filter_map(|s| s.trim().parse::<u64>().ok())
        .collect()
}

fn parse_bool_env(key: &str, default: bool) -> bool {
    std::env::var(key)
        .ok()
        .map(|s| {
            let v = s.trim().to_lowercase();
            v == "true" || v == "1" || v == "yes"
        })
        .unwrap_or(default)
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
fn first_non_empty(candidates: &[Option<&str>]) -> Option<String> {
    candidates
        .iter()
        .copied()
        .flatten()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn resolve_cargo_path(home_dir: &str) -> PathBuf {
    if let Some(explicit) = non_empty_env("ORBITAL_CARGO_PATH") {
        return PathBuf::from(explicit);
    }

    if let Some(cargo_home) = non_empty_env("CARGO_HOME") {
        let candidate = PathBuf::from(cargo_home).join("bin").join("cargo");
        if candidate.is_file() {
            return candidate;
        }
    }

    let home_candidate = PathBuf::from(home_dir)
        .join(".cargo")
        .join("bin")
        .join("cargo");
    if home_candidate.is_file() {
        return home_candidate;
    }

    PathBuf::from("cargo")
}

fn is_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = path.metadata() {
        return (meta.permissions().mode() & 0o111) != 0;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{first_non_empty, AutoUpdateConfig, Config};
    use std::collections::HashSet;
    use std::path::PathBuf;

    #[test]
    fn test_first_non_empty_skips_blank_values() {
        assert_eq!(
            first_non_empty(&[Some(""), Some("   "), Some("valid-token")]),
            Some("valid-token".to_string())
        );
        assert_eq!(first_non_empty(&[None, Some(""), Some("\t")]), None);
        assert_eq!(
            first_non_empty(&[Some("  primary  "), Some("fallback")]),
            Some("primary".to_string())
        );
    }

    #[test]
    fn test_default_model_for_all_agents() {
        let cfg = Config {
            discord_token: "test".to_string(),
            discord_webhook_url: None,
            default_workspace: PathBuf::from("/tmp"),
            agy_path: PathBuf::from("/usr/local/bin/agy"),
            agy_default_model: Some("gemini-pro".to_string()),
            codex_path: PathBuf::from("/usr/local/bin/codex"),
            codex_default_model: Some("gpt-5".to_string()),
            opencode_path: PathBuf::from("/usr/local/bin/opencode"),
            opencode_default_model: Some("opencode/big-pickle".to_string()),
            gemini_dir: PathBuf::from("/tmp/.gemini"),
            codex_dir: PathBuf::from("/tmp/.codex"),
            orbital_env: "test".to_string(),
            allowed_channels: HashSet::new(),
            allowed_categories: HashSet::new(),
            allowed_users: HashSet::new(),
            allowed_roles: HashSet::new(),
            cli_timeout_secs: 600,
            max_relay_depth: 3,
            enable_deliverables: true,
            auto_update: AutoUpdateConfig::default(),
        };

        assert_eq!(cfg.default_model_for("antigravity"), Some("gemini-pro"));
        assert_eq!(cfg.default_model_for("CODEX"), Some("gpt-5"));
        assert_eq!(
            cfg.default_model_for("opencode"),
            Some("opencode/big-pickle")
        );
        assert_eq!(cfg.default_model_for("unknown"), None);
    }

    #[test]
    fn test_parse_u64_set() {
        let parsed = super::parse_u64_set(" 123, invalid, , 456 ,789 ");
        assert_eq!(parsed.len(), 3);
        assert!(parsed.contains(&123));
        assert!(parsed.contains(&456));
        assert!(parsed.contains(&789));
        assert!(super::parse_u64_set("  ").is_empty());
    }
}
