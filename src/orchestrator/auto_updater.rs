use crate::bot::webhook::AgentPersona;
use crate::bot::WebhookDelivery;
use crate::config::AutoUpdateConfig;
use crate::version;
use anyhow::{anyhow, Context, Result};
use chrono::{Duration as ChronoDuration, Utc};
use poise::serenity_prelude as serenity;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{watch, RwLock};
use tracing::{error, info, warn};

const GIT_TIMEOUT_SECS: u64 = 60;
const BUILD_TIMEOUT_SECS: u64 = 900;
const VERSION_CHECK_TIMEOUT_SECS: u64 = 10;

/// 현재 실행 중인 AI 작업 수를 추적하여 유휴(Idle) 상태일 때만 재기동을 허용합니다.
#[derive(Debug)]
pub struct ActiveTaskTracker {
    tx: watch::Sender<usize>,
}

impl Default for ActiveTaskTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ActiveTaskTracker {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(0);
        Self { tx }
    }

    pub fn acquire(&self) -> ActiveTaskGuard {
        self.tx.send_modify(|c| *c += 1);
        ActiveTaskGuard {
            tx: self.tx.clone(),
        }
    }

    pub fn active_count(&self) -> usize {
        *self.tx.borrow()
    }

    pub async fn wait_until_idle(&self) {
        let mut rx = self.tx.subscribe();
        let _ = rx.wait_for(|&c| c == 0).await;
    }
}

/// Drop 시 활성 작업 수를 자동으로 감소시키는 RAII 가드입니다.
#[derive(Debug)]
pub struct ActiveTaskGuard {
    tx: watch::Sender<usize>,
}

impl Drop for ActiveTaskGuard {
    fn drop(&mut self) {
        self.tx.send_modify(|c| *c = c.saturating_sub(1));
    }
}

/// `/status` 명령어에서 조회할 수 있는 자동 업데이터 런타임 상태입니다.
#[derive(Clone, Debug)]
pub struct AutoUpdateStatus {
    pub enabled: bool,
    pub repo_dir: Option<PathBuf>,
    pub remote: String,
    pub branch: String,
    pub interval_secs: u64,
    pub last_checked_at: Option<String>,
    pub last_state: String,
    pub last_failed_commit: Option<String>,
}

impl AutoUpdateStatus {
    pub fn from_config(config: &AutoUpdateConfig) -> Self {
        Self {
            enabled: config.enabled,
            repo_dir: config.repo_dir.clone(),
            remote: config.remote.clone(),
            branch: config.branch.clone(),
            interval_secs: config.interval_secs,
            last_checked_at: None,
            last_state: if config.enabled {
                "대기 중 (초기 점검 예정)".to_string()
            } else {
                "비활성화".to_string()
            },
            last_failed_commit: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RemoteCheckOutcome {
    UpToDate,
    UpdateAvailable {
        local_sha: String,
        remote_sha: String,
    },
    Diverged {
        local_sha: String,
        remote_sha: String,
    },
    DirtyTrackedTree(String),
}

struct CmdOutput {
    status_code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
}

/// 명시 경로 또는 후보 경로의 상위 디렉토리를 역추적해 저장소 루트를 탐지합니다.
pub fn discover_repo_root(explicit: Option<&Path>, candidates: &[PathBuf]) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        if is_orbital_repo_root(dir) {
            return Some(dir.to_path_buf());
        }
        return None;
    }

    for candidate in candidates {
        for ancestor in candidate.ancestors() {
            if is_orbital_repo_root(ancestor) {
                return Some(ancestor.to_path_buf());
            }
        }
    }

    None
}

fn is_orbital_repo_root(dir: &Path) -> bool {
    dir.join(".git").exists()
        && (dir.join("Cargo.toml").is_file()
            || dir.join("orbital-rs").join("Cargo.toml").is_file())
}

fn resolve_crate_dir(repo_dir: &Path) -> PathBuf {
    if repo_dir.join("Cargo.toml").is_file() {
        repo_dir.to_path_buf()
    } else {
        repo_dir.join("orbital-rs")
    }
}

/// systemd의 최소 PATH에서도 cargo/rustc가 동작하도록 cargo bin 경로를 중복 없이 선두에 배치합니다.
pub fn build_cargo_env_path(
    cargo_path: &Path,
    home_dir: Option<&str>,
    current_path: Option<&str>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_unique = |entry: String| {
        if !entry.is_empty() && seen.insert(entry.clone()) {
            parts.push(entry);
        }
    };

    if let Some(parent) = cargo_path.parent() {
        let p = parent.to_string_lossy().to_string();
        if !p.is_empty() {
            push_unique(p);
        }
    }

    if let Some(home) = home_dir {
        if !home.trim().is_empty() {
            let cargo_bin = PathBuf::from(home).join(".cargo").join("bin");
            push_unique(cargo_bin.to_string_lossy().to_string());
        }
    }

    if let Some(cur) = current_path {
        for seg in cur.split(':') {
            push_unique(seg.trim().to_string());
        }
    }

    parts.join(":")
}

/// 신규 빌드 바이너리의 `--version` 출력이 정상 형식인지 검증합니다.
pub fn is_valid_version_output(stdout: &str) -> bool {
    let trimmed = stdout.trim();
    trimmed.starts_with("orbital v") && trimmed.contains("commit:")
}

/// 오류 로그 및 Discord 알림을 위해 stderr의 마지막 max_lines줄을 추출합니다.
pub fn extract_stderr_tail(stderr: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.is_empty() || max_lines == 0 {
        return String::new();
    }
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// 빌드된 바이너리를 대상 실행 경로로 원자적(atomic rename) 교체합니다.
/// 동일 파일이면 별도 복사 없이 성공을 반환합니다.
pub fn install_binary_atomically(built_bin: &Path, target_bin: &Path) -> Result<()> {
    let built_canon = std::fs::canonicalize(built_bin)
        .with_context(|| format!("빌드 바이너리 경로 확인 실패: {}", built_bin.display()))?;
    if let Ok(target_canon) = std::fs::canonicalize(target_bin) {
        if built_canon == target_canon {
            return Ok(());
        }
    }

    let target_parent = target_bin
        .parent()
        .ok_or_else(|| anyhow!("대상 바이너리의 상위 디렉토리를 확인할 수 없습니다"))?;
    let tmp_path = target_parent.join(format!(".orbital.new.{}", std::process::id()));

    let copy_res = (|| -> Result<()> {
        std::fs::copy(built_bin, &tmp_path).with_context(|| {
            format!(
                "임시 바이너리 복사 실패: {} -> {}",
                built_bin.display(),
                tmp_path.display()
            )
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&tmp_path)?.permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&tmp_path, perms)?;
        }

        if target_bin.exists() {
            let bak_path = backup_path_for(target_bin);
            if let Err(e) = std::fs::copy(target_bin, &bak_path) {
                warn!(
                    "⚠️ [Auto Updater] 기존 바이너리 백업 실패 ({}): {}",
                    bak_path.display(),
                    e
                );
            }
        }

        std::fs::rename(&tmp_path, target_bin).with_context(|| {
            format!(
                "바이너리 원자적 교체 실패: {} -> {}",
                tmp_path.display(),
                target_bin.display()
            )
        })?;
        Ok(())
    })();

    if copy_res.is_err() && tmp_path.exists() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    copy_res
}

fn backup_path_for(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".bak");
    path.with_file_name(name)
}

fn short_sha(sha: &str) -> &str {
    if sha.len() > 7 {
        &sha[..7]
    } else {
        sha
    }
}

fn now_kst_string() -> String {
    (Utc::now() + ChronoDuration::hours(9))
        .format("%Y-%m-%d %H:%M:%S KST")
        .to_string()
}

async fn run_command_with_timeout(
    mut cmd: Command,
    timeout_secs: u64,
    label: &str,
) -> Result<CmdOutput> {
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
        .await
        .with_context(|| format!("{} 시간 초과 ({}s)", label, timeout_secs))?
        .with_context(|| format!("{} 실행 실패", label))?;

    Ok(CmdOutput {
        status_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

async fn run_git(repo_dir: &Path, args: &[&str], timeout_secs: u64) -> Result<CmdOutput> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_dir);
    cmd.args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    run_command_with_timeout(cmd, timeout_secs, &format!("git {}", args.join(" "))).await
}

/// 원격 브랜치를 fetch하고 로컬 상태(최신, 분기, 미커밋 추적 변경, 업데이트 가능)를 판별합니다.
pub async fn check_remote_update(
    repo_dir: &Path,
    remote: &str,
    branch: &str,
) -> Result<RemoteCheckOutcome> {
    let fetch = run_git(
        repo_dir,
        &["fetch", "--quiet", remote, branch],
        GIT_TIMEOUT_SECS,
    )
    .await?;
    if !fetch.success {
        return Err(anyhow!(
            "git fetch 실패 (exit {:?}): {}",
            fetch.status_code,
            extract_stderr_tail(&fetch.stderr, 5)
        ));
    }

    let local_out = run_git(repo_dir, &["rev-parse", "HEAD"], GIT_TIMEOUT_SECS).await?;
    if !local_out.success {
        return Err(anyhow!(
            "로컬 HEAD 조회 실패: {}",
            extract_stderr_tail(&local_out.stderr, 5)
        ));
    }
    let local_sha = local_out.stdout.trim().to_string();

    let remote_ref = format!("{}/{}", remote, branch);
    let remote_out = run_git(repo_dir, &["rev-parse", &remote_ref], GIT_TIMEOUT_SECS).await?;
    if !remote_out.success {
        return Err(anyhow!(
            "원격 브랜치({}) 조회 실패: {}",
            remote_ref,
            extract_stderr_tail(&remote_out.stderr, 5)
        ));
    }
    let remote_sha = remote_out.stdout.trim().to_string();

    if local_sha == remote_sha {
        return Ok(RemoteCheckOutcome::UpToDate);
    }

    let anc_out = run_git(
        repo_dir,
        &["merge-base", "--is-ancestor", &local_sha, &remote_sha],
        GIT_TIMEOUT_SECS,
    )
    .await?;
    if !anc_out.success {
        return Ok(RemoteCheckOutcome::Diverged {
            local_sha,
            remote_sha,
        });
    }

    let status_out = run_git(
        repo_dir,
        &["status", "--porcelain", "--untracked-files=no"],
        GIT_TIMEOUT_SECS,
    )
    .await?;
    if !status_out.success {
        return Err(anyhow!(
            "git status 확인 실패: {}",
            extract_stderr_tail(&status_out.stderr, 5)
        ));
    }
    let dirty = status_out.stdout.trim().to_string();
    if !dirty.is_empty() {
        return Ok(RemoteCheckOutcome::DirtyTrackedTree(dirty));
    }

    Ok(RemoteCheckOutcome::UpdateAvailable {
        local_sha,
        remote_sha,
    })
}

async fn pull_ff_only(repo_dir: &Path, remote: &str, branch: &str) -> Result<()> {
    let pull = run_git(
        repo_dir,
        &["pull", "--ff-only", remote, branch],
        GIT_TIMEOUT_SECS,
    )
    .await?;
    if !pull.success {
        return Err(anyhow!(
            "git pull --ff-only 실패 (exit {:?}): {}",
            pull.status_code,
            extract_stderr_tail(&pull.stderr, 8)
        ));
    }
    Ok(())
}

async fn verify_binary_version(bin_path: &Path) -> Result<String> {
    let mut cmd = Command::new(bin_path);
    cmd.arg("--version");
    let out = run_command_with_timeout(cmd, VERSION_CHECK_TIMEOUT_SECS, "신규 바이너리 --version")
        .await?;
    if !out.success {
        return Err(anyhow!(
            "바이너리 --version 실패 (exit {:?}): {}",
            out.status_code,
            extract_stderr_tail(&out.stderr, 5)
        ));
    }
    if !is_valid_version_output(&out.stdout) {
        return Err(anyhow!(
            "바이너리 --version 출력 형식이 비정상입니다: {}",
            out.stdout.trim()
        ));
    }
    Ok(out.stdout.trim().to_string())
}

/// 백그라운드에서 원격 업데이트를 감시·빌드·검증하고 유휴 상태에서 안전하게 재기동합니다.
pub struct AutoUpdater {
    config: AutoUpdateConfig,
    orbital_env: String,
    task_tracker: Arc<ActiveTaskTracker>,
    webhook: Arc<WebhookDelivery>,
    status: Arc<RwLock<AutoUpdateStatus>>,
}

impl AutoUpdater {
    pub fn new(
        config: AutoUpdateConfig,
        orbital_env: String,
        task_tracker: Arc<ActiveTaskTracker>,
        webhook: Arc<WebhookDelivery>,
    ) -> Self {
        let initial_status = AutoUpdateStatus::from_config(&config);
        Self {
            config,
            orbital_env,
            task_tracker,
            webhook,
            status: Arc::new(RwLock::new(initial_status)),
        }
    }

    pub fn status_handle(&self) -> Arc<RwLock<AutoUpdateStatus>> {
        self.status.clone()
    }

    pub fn spawn(self: Arc<Self>, shard_manager: Arc<serenity::ShardManager>) {
        if !self.config.enabled {
            info!("ℹ️ [Auto Updater] 비활성화 상태로 유지합니다.");
            return;
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            candidates.push(exe);
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd);
        }

        let repo_dir = match discover_repo_root(self.config.repo_dir.as_deref(), &candidates) {
            Some(dir) => dir,
            None => {
                warn!(
                    "⚠️ [Auto Updater] Git 저장소 루트(Cargo.toml 포함)를 찾지 못했습니다. ORBITAL_REPO_DIR 설정을 확인하세요."
                );
                let status = self.status.clone();
                tokio::spawn(async move {
                    let mut s = status.write().await;
                    s.last_state = "저장소 경로 미발견 (비활성)".to_string();
                });
                return;
            }
        };

        info!(
            "🔄 [Auto Updater] 백그라운드 감시 시작 (저장소: {}, 대상: {}/{}, 주기: {}s)",
            repo_dir.display(),
            self.config.remote,
            self.config.branch,
            self.config.interval_secs
        );

        let status = self.status.clone();
        let repo_dir_for_status = repo_dir.clone();
        tokio::spawn(async move {
            {
                let mut s = status.write().await;
                s.repo_dir = Some(repo_dir_for_status);
                s.last_state = "감시 중".to_string();
            }

            loop {
                tokio::time::sleep(Duration::from_secs(self.config.interval_secs)).await;
                if self.check_and_apply_once(&repo_dir, &shard_manager).await {
                    break;
                }
            }
        });
    }

    async fn set_state(&self, state: impl Into<String>) {
        let mut s = self.status.write().await;
        s.last_state = state.into();
    }

    async fn set_failed_commit(&self, sha: String, state: impl Into<String>) {
        let mut s = self.status.write().await;
        s.last_failed_commit = Some(sha);
        s.last_state = state.into();
    }

    async fn notify(&self, message: &str) {
        if !self.config.notify_webhook {
            return;
        }
        if let Err(e) = self
            .webhook
            .send_persona_message(AgentPersona::OrbitalCore, message, None)
            .await
        {
            warn!("⚠️ [Auto Updater] 웹훅 알림 전송 생략/실패: {}", e);
        }
    }

    /// 1회 업데이트 점검 및 적용을 수행합니다. 재기동 절차가 시작되면 true를 반환합니다.
    async fn check_and_apply_once(
        &self,
        repo_dir: &Path,
        shard_manager: &Arc<serenity::ShardManager>,
    ) -> bool {
        {
            let mut s = self.status.write().await;
            s.last_checked_at = Some(now_kst_string());
        }

        let outcome =
            match check_remote_update(repo_dir, &self.config.remote, &self.config.branch).await {
                Ok(o) => o,
                Err(e) => {
                    warn!("⚠️ [Auto Updater] 원격 점검 실패: {}", e);
                    self.set_state(format!("원격 점검 실패: {}", e)).await;
                    return false;
                }
            };

        let (local_sha, remote_sha) = match outcome {
            RemoteCheckOutcome::UpToDate => {
                self.set_state("최신 버전 유지 중").await;
                return false;
            }
            RemoteCheckOutcome::Diverged {
                local_sha,
                remote_sha,
            } => {
                warn!(
                    "⚠️ [Auto Updater] 로컬({})과 원격({}) 이력이 분기되어 자동 업데이트를 중단합니다.",
                    short_sha(&local_sha),
                    short_sha(&remote_sha)
                );
                self.set_state(format!(
                    "이력 분기 감지 ({} ≠ {}) - 수동 확인 필요",
                    short_sha(&local_sha),
                    short_sha(&remote_sha)
                ))
                .await;
                return false;
            }
            RemoteCheckOutcome::DirtyTrackedTree(dirty) => {
                let first_line = dirty.lines().next().unwrap_or("tracked changes");
                warn!(
                    "⚠️ [Auto Updater] 미커밋 변경 사항이 있어 자동 업데이트를 보류합니다: {}",
                    first_line
                );
                self.set_state("로컬 수정 사항 감지 - 업데이트 보류").await;
                return false;
            }
            RemoteCheckOutcome::UpdateAvailable {
                local_sha,
                remote_sha,
            } => (local_sha, remote_sha),
        };

        {
            let s = self.status.read().await;
            if s.last_failed_commit.as_deref() == Some(remote_sha.as_str()) {
                return false;
            }
        }

        info!(
            "🚀 [Auto Updater] 신규 커밋 감지: {} -> {} ({}/{})",
            short_sha(&local_sha),
            short_sha(&remote_sha),
            self.config.remote,
            self.config.branch
        );
        self.set_state(format!(
            "업데이트 반영 중 ({} → {})",
            short_sha(&local_sha),
            short_sha(&remote_sha)
        ))
        .await;

        if let Err(e) = pull_ff_only(repo_dir, &self.config.remote, &self.config.branch).await {
            error!("❌ [Auto Updater] {}", e);
            self.set_failed_commit(remote_sha.clone(), format!("git pull 실패: {}", e))
                .await;
            self.notify(&format!(
                "⚠️ **[Auto Updater | {}]** git pull 실패로 기존 버전을 유지합니다.\n• 커밋: {} → {}\n• 오류: {}",
                self.orbital_env,
                short_sha(&local_sha),
                short_sha(&remote_sha),
                e
            ))
            .await;
            return false;
        }

        let rs_dir = resolve_crate_dir(repo_dir);
        let built_bin = rs_dir.join("target").join("release").join("orbital");

        // 기존 릴리즈 바이너리가 있으면 최선 백업
        if built_bin.is_file() {
            let bak = backup_path_for(&built_bin);
            if let Err(e) = std::fs::copy(&built_bin, &bak) {
                warn!(
                    "⚠️ [Auto Updater] 기존 릴리즈 바이너리 백업 실패 ({}): {}",
                    bak.display(),
                    e
                );
            }
        }

        self.set_state(format!("신규 커밋({}) 빌드 중...", short_sha(&remote_sha)))
            .await;

        if let Err(e) = self.build_release(&rs_dir).await {
            error!("❌ [Auto Updater] 빌드 실패 (기존 프로세스 유지): {}", e);
            self.set_failed_commit(
                remote_sha.clone(),
                format!("빌드 실패 ({})", short_sha(&remote_sha)),
            )
            .await;
            self.notify(&format!(
                "❌ **[Auto Updater | {}]** 릴리즈 빌드 실패로 재기동을 취소했습니다 (기존 **{}** 유지).\n• 커밋: {} → {}\n```text\n{}\n```",
                self.orbital_env,
                version::VERSION,
                short_sha(&local_sha),
                short_sha(&remote_sha),
                e
            ))
            .await;
            return false;
        }

        let new_version_line = match verify_binary_version(&built_bin).await {
            Ok(v) => v,
            Err(e) => {
                error!("❌ [Auto Updater] 신규 바이너리 검증 실패: {}", e);
                self.set_failed_commit(
                    remote_sha.clone(),
                    format!("바이너리 검증 실패 ({})", short_sha(&remote_sha)),
                )
                .await;
                self.notify(&format!(
                    "❌ **[Auto Updater | {}]** 신규 바이너리 \"--version\" 검증 실패로 재기동을 취소했습니다 (기존 **{}** 유지).\n• 오류: {}",
                    self.orbital_env,
                    version::VERSION,
                    e
                ))
                .await;
                return false;
            }
        };

        // 실행 중인 바이너리가 target/release/orbital과 다른 위치에 설치된 경우 원자적 교체
        if let Ok(current_exe) = std::env::current_exe() {
            if let Err(e) = install_binary_atomically(&built_bin, &current_exe) {
                error!("❌ [Auto Updater] 바이너리 교체 실패: {}", e);
                self.set_failed_commit(
                    remote_sha.clone(),
                    format!("바이너리 교체 실패 ({})", short_sha(&remote_sha)),
                )
                .await;
                self.notify(&format!(
                    "❌ **[Auto Updater | {}]** 바이너리 교체 실패로 재기동을 취소했습니다 (기존 **{}** 유지).\n• 오류: {}",
                    self.orbital_env,
                    version::VERSION,
                    e
                ))
                .await;
                return false;
            }

            if let Err(e) = verify_binary_version(&current_exe).await {
                error!("❌ [Auto Updater] 교체된 바이너리 검증 실패: {}", e);
                self.set_failed_commit(
                    remote_sha.clone(),
                    format!("교체 바이너리 검증 실패 ({})", short_sha(&remote_sha)),
                )
                .await;
                return false;
            }
        }

        // 실행 중인 AI 작업이 모두 끝날 때까지 대기
        let active = self.task_tracker.active_count();
        if active > 0 {
            info!(
                "⏳ [Auto Updater] 진행 중인 AI 작업 {}건 완료 대기 후 재기동합니다.",
                active
            );
            self.set_state(format!("진행 중 AI 작업 완료 대기 중 ({}건)", active))
                .await;
            self.task_tracker.wait_until_idle().await;
        }

        self.set_state(format!("재기동 중 ({})", short_sha(&remote_sha)))
            .await;
        info!(
            "✅ [Auto Updater] 빌드·검증 완료 ({}) → 프로세스를 종료하여 systemd 재기동을 요청합니다.",
            new_version_line
        );

        self.notify(&format!(
            "🔄 **[Auto Updater | {}]** 새 버전 빌드 및 검증 완료. 유휴 상태 확인 후 재기동합니다.\n• 이전: **{}** (commit: {})\n• 신규: **{}**",
            self.orbital_env,
            version::VERSION,
            version::GIT_COMMIT,
            new_version_line
        ))
        .await;

        let _ = tokio::time::timeout(Duration::from_secs(5), shard_manager.shutdown_all()).await;

        if self.config.exit_code != 0 {
            std::process::exit(self.config.exit_code);
        }

        // client.start().await가 정상 반환되도록 잠시 대기 후 잔여 시 종료 폴백
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            std::process::exit(0);
        });

        true
    }

    async fn build_release(&self, rs_dir: &Path) -> Result<()> {
        let mut cmd = if Path::new("/usr/bin/nice").is_file() {
            let mut c = Command::new("/usr/bin/nice");
            c.args(["-n", "19"]);
            c.arg(&self.config.cargo_path);
            c
        } else {
            Command::new(&self.config.cargo_path)
        };

        cmd.current_dir(rs_dir);
        cmd.args(["build", "--release"]);

        let home_dir = std::env::var("HOME").ok();
        let current_path = std::env::var("PATH").ok();
        let env_path = build_cargo_env_path(
            &self.config.cargo_path,
            home_dir.as_deref(),
            current_path.as_deref(),
        );
        cmd.env("PATH", env_path);

        if let Some(jobs) = self.config.build_jobs {
            if jobs > 0 {
                cmd.env("CARGO_BUILD_JOBS", jobs.to_string());
            }
        }

        let out =
            run_command_with_timeout(cmd, BUILD_TIMEOUT_SECS, "cargo build --release").await?;
        if !out.success {
            let tail = extract_stderr_tail(&out.stderr, 15);
            return Err(anyhow!(
                "exit {:?}\n{}",
                out.status_code,
                if tail.is_empty() {
                    "(stderr 비어 있음)".to_string()
                } else {
                    tail
                }
            ));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{}_{}", prefix, Uuid::new_v4()));
            fs::create_dir_all(&path).expect("임시 디렉토리 생성 실패");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn test_active_task_tracker_wait_until_idle() {
        let tracker = Arc::new(ActiveTaskTracker::new());
        assert_eq!(tracker.active_count(), 0);

        let g1 = tracker.acquire();
        let g2 = tracker.acquire();
        assert_eq!(tracker.active_count(), 2);

        let wait_tracker = tracker.clone();
        let handle = tokio::spawn(async move {
            wait_tracker.wait_until_idle().await;
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!handle.is_finished());

        drop(g1);
        assert_eq!(tracker.active_count(), 1);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!handle.is_finished());

        drop(g2);
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("유휴 대기 타임아웃")
            .expect("태스크 패닉");
        assert_eq!(tracker.active_count(), 0);
    }

    #[test]
    fn test_discover_repo_root_from_nested_binary_path() {
        let temp = TempDirGuard::new("orbital_discover");
        let repo = temp.path().join("repo");
        let exe = repo.join("target").join("release").join("orbital");

        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(repo.join("Cargo.toml"), "[package]").unwrap();
        fs::write(&exe, "bin").unwrap();

        let found = discover_repo_root(None, &[exe]);
        assert_eq!(found.as_deref(), Some(repo.as_path()));
        assert_eq!(resolve_crate_dir(&repo), repo);

        // 구형 orbital-rs/ 하위 구조 호환성 확인
        let legacy_repo = temp.path().join("legacy_repo");
        let legacy_exe = legacy_repo
            .join("orbital-rs")
            .join("target")
            .join("release")
            .join("orbital");
        fs::create_dir_all(legacy_repo.join(".git")).unwrap();
        fs::create_dir_all(legacy_exe.parent().unwrap()).unwrap();
        fs::write(legacy_repo.join("orbital-rs").join("Cargo.toml"), "[package]").unwrap();
        fs::write(&legacy_exe, "bin").unwrap();
        assert_eq!(
            discover_repo_root(None, &[legacy_exe]).as_deref(),
            Some(legacy_repo.as_path())
        );
        assert_eq!(
            resolve_crate_dir(&legacy_repo),
            legacy_repo.join("orbital-rs")
        );

        let explicit_missing = discover_repo_root(Some(temp.path()), &[]);
        assert!(explicit_missing.is_none());

        let explicit_ok = discover_repo_root(Some(&repo), &[]);
        assert_eq!(explicit_ok.as_deref(), Some(repo.as_path()));
    }

    #[test]
    fn test_build_cargo_env_path_prepends_cargo_bin() {
        let built = build_cargo_env_path(
            Path::new("/opt/cargo/bin/cargo"),
            Some("/home/devuser"),
            Some("/usr/local/bin:/usr/bin:/opt/cargo/bin"),
        );
        assert_eq!(
            built,
            "/opt/cargo/bin:/home/devuser/.cargo/bin:/usr/local/bin:/usr/bin"
        );
    }

    #[test]
    fn test_is_valid_version_output() {
        assert!(is_valid_version_output(
            "orbital v2026.12.20-build1 (commit: af64f6b, built: 2026-12-20 15:02:28 KST)\n"
        ));
        assert!(!is_valid_version_output("invalid output"));
        assert!(!is_valid_version_output("orbital v2026.12.20-build1"));
        assert!(!is_valid_version_output(""));
    }

    #[test]
    fn test_install_binary_atomically_replaces_and_backs_up() {
        let temp = TempDirGuard::new("orbital_install");
        let built = temp.path().join("built_orbital");
        let target = temp.path().join("installed_orbital");
        let bak = temp.path().join("installed_orbital.bak");

        fs::write(&target, b"old-binary").unwrap();
        fs::write(&built, b"new-binary").unwrap();

        // 동일 경로 호출은 no-op
        install_binary_atomically(&target, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old-binary");

        // 다른 경로 교체 시 백업 생성 및 내용 교체 확인
        install_binary_atomically(&built, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        assert_eq!(fs::read(&bak).unwrap(), b"old-binary");
    }

    #[tokio::test]
    async fn test_git_check_and_ff_pull_with_local_bare_repo() {
        let temp = TempDirGuard::new("orbital_git_update");
        let bare = temp.path().join("remote.git");
        let work1 = temp.path().join("work1");
        let work2 = temp.path().join("work2");

        let bare_str = bare.to_string_lossy().to_string();
        let work1_str = work1.to_string_lossy().to_string();
        let work2_str = work2.to_string_lossy().to_string();

        async fn git_ok(dir: &Path, args: &[&str]) {
            let out = run_git(dir, args, 30).await.expect("git 실행 실패");
            assert!(
                out.success,
                "git {:?} 실패: stdout={}, stderr={}",
                args, out.stdout, out.stderr
            );
        }

        git_ok(temp.path(), &["init", "--bare", "-b", "main", &bare_str]).await;
        git_ok(temp.path(), &["clone", &bare_str, &work1_str]).await;
        git_ok(&work1, &["config", "user.name", "Test"]).await;
        git_ok(&work1, &["config", "user.email", "test@example.com"]).await;
        fs::write(work1.join("README.md"), "v1\n").unwrap();
        git_ok(&work1, &["add", "README.md"]).await;
        git_ok(&work1, &["commit", "-m", "initial"]).await;
        git_ok(&work1, &["push", "-u", "origin", "main"]).await;

        git_ok(temp.path(), &["clone", &bare_str, &work2_str]).await;
        git_ok(&work2, &["config", "user.name", "Test"]).await;
        git_ok(&work2, &["config", "user.email", "test@example.com"]).await;

        // 1. 초기 상태: 최신
        let state = check_remote_update(&work2, "origin", "main").await.unwrap();
        assert_eq!(state, RemoteCheckOutcome::UpToDate);

        // 2. 원격에 새 커밋 푸시 → UpdateAvailable 감지
        fs::write(work1.join("README.md"), "v2\n").unwrap();
        git_ok(&work1, &["add", "README.md"]).await;
        git_ok(&work1, &["commit", "-m", "second"]).await;
        git_ok(&work1, &["push", "origin", "main"]).await;

        let state = check_remote_update(&work2, "origin", "main").await.unwrap();
        assert!(matches!(state, RemoteCheckOutcome::UpdateAvailable { .. }));

        // 3. tracked 파일 수정 시 DirtyTrackedTree 차단 (untracked 파일은 무시)
        fs::write(work2.join("untracked.tmp"), "ignore me").unwrap();
        fs::write(work2.join("README.md"), "local edit\n").unwrap();
        let state = check_remote_update(&work2, "origin", "main").await.unwrap();
        assert!(matches!(state, RemoteCheckOutcome::DirtyTrackedTree(_)));

        // 4. clean 복구 후 ff-only pull 성공 및 UpToDate 전환
        git_ok(&work2, &["checkout", "--", "README.md"]).await;
        let state = check_remote_update(&work2, "origin", "main").await.unwrap();
        assert!(matches!(state, RemoteCheckOutcome::UpdateAvailable { .. }));

        pull_ff_only(&work2, "origin", "main").await.unwrap();
        assert_eq!(fs::read_to_string(work2.join("README.md")).unwrap(), "v2\n");
        let state = check_remote_update(&work2, "origin", "main").await.unwrap();
        assert_eq!(state, RemoteCheckOutcome::UpToDate);
    }
}
