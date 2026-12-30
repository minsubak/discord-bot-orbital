use crate::orchestrator::handoff::{
    append_handoff_entry, collect_git_status_summary, default_conclusion,
    format_delta_handoff_block, now_kst_short, summarize_request, HandoffEntry,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{error, info};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChannelSessionData {
    #[serde(default)]
    pub agent_sessions: HashMap<String, String>,
    #[serde(default)]
    pub working_dir_sessions: HashMap<String, HashMap<String, String>>,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default)]
    pub sticky_agent: Option<String>,
    #[serde(default)]
    pub agent_models: HashMap<String, String>,
    #[serde(default)]
    pub handoff_ledger: Vec<HandoffEntry>,
    #[serde(default)]
    pub agent_last_seen_seq: HashMap<String, u64>,
}

impl Default for ChannelSessionData {
    fn default() -> Self {
        Self {
            agent_sessions: HashMap::new(),
            working_dir_sessions: HashMap::new(),
            working_dir: "/workspace/discord-bot-orbital".to_string(),
            sticky_agent: None,
            agent_models: HashMap::new(),
            handoff_ledger: Vec::new(),
            agent_last_seen_seq: HashMap::new(),
        }
    }
}

pub struct SessionManager {
    sessions_file: PathBuf,
    default_workspace: PathBuf,
    // 채널 ID -> 세션 데이터
    data: Arc<RwLock<HashMap<String, ChannelSessionData>>>,
}

impl SessionManager {
    pub async fn new(workspace: &Path) -> Self {
        let sessions_file = workspace.join(".orbital_sessions.json");
        let default_workspace = workspace.to_path_buf();
        let mut map = HashMap::new();

        if sessions_file.exists() {
            match tokio::fs::read_to_string(&sessions_file).await {
                Ok(content) => {
                    match serde_json::from_str::<HashMap<String, ChannelSessionData>>(&content) {
                        Ok(parsed) => {
                            info!("📂 [세션 복원 완료] 총 {}개 채널 세션 로드됨", parsed.len());
                            map = parsed;
                        }
                        Err(e) => {
                            error!(
                                "⚠️ [세션 파싱 실패] 파일 손상: {:?}, 오류: {}",
                                sessions_file, e
                            );
                        }
                    }
                }
                Err(e) => {
                    error!("⚠️ [세션 파일 읽기 실패] {:?}, 오류: {}", sessions_file, e);
                }
            }
        }

        Self {
            sessions_file,
            default_workspace,
            data: Arc::new(RwLock::new(map)),
        }
    }

    /// 채널의 세션 데이터를 조회하거나 새로 생성
    pub async fn get_channel_session(&self, channel_id: u64) -> ChannelSessionData {
        let key = channel_id.to_string();
        let map = self.data.read().await;
        if let Some(session) = map.get(&key) {
            session.clone()
        } else {
            ChannelSessionData {
                working_dir: self.default_workspace.to_string_lossy().to_string(),
                ..Default::default()
            }
        }
    }

    /// 채널에 특정 에이전트의 세션 ID 바인딩
    pub async fn attach_agent_session(
        &self,
        channel_id: u64,
        agent_name: &str,
        session_id: &str,
        working_dir: Option<&str>,
    ) -> Result<()> {
        let key = channel_id.to_string();
        let mut map = self.data.write().await;
        let entry = map.entry(key).or_insert_with(|| ChannelSessionData {
            working_dir: self.default_workspace.to_string_lossy().to_string(),
            ..Default::default()
        });

        let target_dir = working_dir.unwrap_or(&entry.working_dir).to_string();
        entry.working_dir = target_dir.clone();

        let agent = agent_name.to_lowercase();
        entry
            .agent_sessions
            .insert(agent.clone(), session_id.to_string());

        let dir_map = entry.working_dir_sessions.entry(target_dir).or_default();
        dir_map.insert(agent, session_id.to_string());

        self.save_to_disk(&map).await
    }

    /// 채널의 상시 채팅 감시(Sticky) 에이전트 설정
    pub async fn set_sticky_agent(&self, channel_id: u64, agent: Option<String>) -> Result<()> {
        let key = channel_id.to_string();
        let mut map = self.data.write().await;
        let entry = map.entry(key).or_insert_with(|| ChannelSessionData {
            working_dir: self.default_workspace.to_string_lossy().to_string(),
            ..Default::default()
        });

        entry.sticky_agent = agent.map(|a| a.to_lowercase());
        self.save_to_disk(&map).await
    }

    /// 채널의 세션 언바인딩 (detach)
    pub async fn detach_channel(&self, channel_id: u64, agent_name: Option<&str>) -> Result<bool> {
        let key = channel_id.to_string();
        let mut map = self.data.write().await;
        if let Some(entry) = map.get_mut(&key) {
            if let Some(agent) = agent_name {
                let removed = entry.agent_sessions.remove(&agent.to_lowercase()).is_some();
                self.save_to_disk(&map).await?;
                return Ok(removed);
            } else {
                map.remove(&key);
                self.save_to_disk(&map).await?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 대상 에이전트가 아직 보지 못한 타 에이전트 작업 요약(Delta)과 현재 git status를 조합합니다.
    pub async fn build_delta_handoff(
        &self,
        channel_id: u64,
        target_agent: &str,
        working_dir: &str,
    ) -> (Option<String>, u64) {
        let target_norm = target_agent.trim().to_lowercase();
        let (ledger, last_seen, max_seq) = {
            let map = self.data.read().await;
            if let Some(entry) = map.get(&channel_id.to_string()) {
                let seen = entry
                    .agent_last_seen_seq
                    .get(&target_norm)
                    .copied()
                    .unwrap_or(0);
                let max_s = entry.handoff_ledger.iter().map(|e| e.seq).max().unwrap_or(0);
                (entry.handoff_ledger.clone(), seen, max_s)
            } else {
                return (None, 0);
            }
        };

        let has_unseen_other = ledger
            .iter()
            .any(|e| e.seq > last_seen && e.agent.to_lowercase() != target_norm);
        if !has_unseen_other {
            return (None, max_seq);
        }

        let (_files, live_status) = collect_git_status_summary(working_dir).await;
        let block =
            format_delta_handoff_block(&target_norm, &ledger, last_seen, live_status.as_deref());
        (block, max_seq)
    }

    /// 완료된 턴의 요약과 실제 변경 파일/커밋을 채널 공유 핸드오프 원장에 기록합니다.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_handoff_turn(
        &self,
        channel_id: u64,
        agent: &str,
        caller: &str,
        raw_request: &str,
        response: &str,
        changed_files: Vec<String>,
        commit_sha: Option<String>,
    ) -> Result<()> {
        let key = channel_id.to_string();
        let mut map = self.data.write().await;
        let entry = map.entry(key).or_insert_with(|| ChannelSessionData {
            working_dir: self.default_workspace.to_string_lossy().to_string(),
            ..Default::default()
        });

        let item = HandoffEntry {
            seq: 0,
            timestamp_kst: now_kst_short(),
            agent: agent.to_string(),
            caller: caller.to_string(),
            request_summary: summarize_request(raw_request),
            conclusion: default_conclusion(response),
            changed_files,
            commit_sha,
        };
        append_handoff_entry(&mut entry.handoff_ledger, &mut entry.agent_last_seen_seq, item);
        self.save_to_disk(&map).await
    }

    /// 채널별 특정 에이전트의 모델 오버라이드를 설정하거나 해제(None/빈 값)합니다.
    pub async fn set_agent_model(
        &self,
        channel_id: u64,
        agent_name: &str,
        model: Option<String>,
    ) -> Result<()> {
        let key = channel_id.to_string();
        let mut map = self.data.write().await;
        let entry = map.entry(key).or_insert_with(|| ChannelSessionData {
            working_dir: self.default_workspace.to_string_lossy().to_string(),
            ..Default::default()
        });
        let agent = agent_name.trim().to_lowercase();
        match model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()) {
            Some(m) => {
                entry.agent_models.insert(agent, m);
            }
            None => {
                entry.agent_models.remove(&agent);
            }
        }
        self.save_to_disk(&map).await
    }

    /// 채널에 설정된 특정 에이전트의 모델 오버라이드를 조회합니다.
    pub async fn get_agent_model(&self, channel_id: u64, agent_name: &str) -> Option<String> {
        let key = channel_id.to_string();
        let agent = agent_name.trim().to_lowercase();
        let map = self.data.read().await;
        map.get(&key)
            .and_then(|e| e.agent_models.get(&agent).cloned())
    }

    /// 채널의 공유 핸드오프 원장과 동기화 포인터를 초기화하고 삭제된 건수를 반환합니다.
    pub async fn clear_handoff_ledger(&self, channel_id: u64) -> Result<usize> {
        let key = channel_id.to_string();
        let mut map = self.data.write().await;
        if let Some(entry) = map.get_mut(&key) {
            let removed = entry.handoff_ledger.len();
            entry.handoff_ledger.clear();
            entry.agent_last_seen_seq.clear();
            self.save_to_disk(&map).await?;
            return Ok(removed);
        }
        Ok(0)
    }

    /// 사용 가능한 세션 목록 전체 조회
    pub async fn list_sessions(&self) -> HashMap<String, ChannelSessionData> {
        self.data.read().await.clone()
    }

    /// 디스크로 원자적 저장
    async fn save_to_disk(&self, map: &HashMap<String, ChannelSessionData>) -> Result<()> {
        let json = serde_json::to_string_pretty(map)?;
        let temp_file = self.sessions_file.with_extension("tmp");
        tokio::fs::write(&temp_file, json).await?;
        tokio::fs::rename(temp_file, &self.sessions_file).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_session_model_override_and_ledger_clear() {
        let tmp_dir = std::env::temp_dir().join(format!("orbital_sess_test_{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&tmp_dir).await.unwrap();

        let mgr = SessionManager::new(&tmp_dir).await;
        let ch = 4242u64;

        mgr.set_agent_model(ch, "opencode", Some("opencode/big-pickle".to_string()))
            .await
            .unwrap();
        assert_eq!(
            mgr.get_agent_model(ch, "opencode").await.as_deref(),
            Some("opencode/big-pickle")
        );

        mgr.record_handoff_turn(
            ch,
            "antigravity",
            "alice",
            "설계 요청",
            "아키텍처 확정",
            vec!["src/lib.rs".to_string()],
            Some("abc1234".to_string()),
        )
        .await
        .unwrap();

        let data = mgr.get_channel_session(ch).await;
        assert_eq!(data.handoff_ledger.len(), 1);
        assert_eq!(data.agent_last_seen_seq.get("antigravity"), Some(&1));

        let removed = mgr.clear_handoff_ledger(ch).await.unwrap();
        assert_eq!(removed, 1);
        let cleared = mgr.get_channel_session(ch).await;
        assert!(cleared.handoff_ledger.is_empty());
        assert!(cleared.agent_last_seen_seq.is_empty());

        mgr.set_agent_model(ch, "opencode", None).await.unwrap();
        assert!(mgr.get_agent_model(ch, "opencode").await.is_none());

        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    }
}
