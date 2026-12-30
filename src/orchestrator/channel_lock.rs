use crate::orchestrator::handoff::now_kst_short;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::OwnedMutexGuard;

/// 특정 채널에서 현재 실행 중인 작업 메타데이터입니다.
#[derive(Clone, Debug)]
pub struct ActiveChannelJob {
    pub agent_key: String,
    pub caller: String,
    pub started_at_kst: String,
}

/// 채널 실행 락 RAII 가드입니다. 드롭 시 활성 작업 상태가 자동으로 해제됩니다.
pub struct ChannelExecGuard {
    _guard: OwnedMutexGuard<()>,
    channel_id: u64,
    active: Arc<RwLock<HashMap<u64, ActiveChannelJob>>>,
}

impl Drop for ChannelExecGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.active.write() {
            map.remove(&self.channel_id);
        }
    }
}

struct QueueCountGuard {
    channel_id: u64,
    queued: Arc<RwLock<HashMap<u64, usize>>>,
}

impl Drop for QueueCountGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.queued.write() {
            if let Some(count) = map.get_mut(&self.channel_id) {
                if *count <= 1 {
                    map.remove(&self.channel_id);
                } else {
                    *count -= 1;
                }
            }
        }
    }
}

/// 동일 채널 내에서 여러 AI CLI가 워크스페이스를 동시 수정하여 충돌(.git/index.lock 등)하는 것을 방지하는
/// 채널 단위 직렬화 게이트입니다. 서로 다른 채널은 병렬로 동작합니다.
pub struct ChannelExecutionGate {
    locks: Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>,
    active: Arc<RwLock<HashMap<u64, ActiveChannelJob>>>,
    queued: Arc<RwLock<HashMap<u64, usize>>>,
}

impl Default for ChannelExecutionGate {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelExecutionGate {
    pub fn new() -> Self {
        Self {
            locks: Mutex::new(HashMap::new()),
            active: Arc::new(RwLock::new(HashMap::new())),
            queued: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn channel_mutex(&self, channel_id: u64) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(channel_id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// 즉시 락 획득을 시도합니다. 이미 사용 중이면 현재 실행 중인 작업 정보를 돌려줍니다.
    pub fn try_acquire(
        &self,
        channel_id: u64,
        agent_key: &str,
        caller: &str,
    ) -> Result<ChannelExecGuard, Option<ActiveChannelJob>> {
        let mutex = self.channel_mutex(channel_id);
        match mutex.try_lock_owned() {
            Ok(guard) => {
                if let Ok(mut map) = self.active.write() {
                    map.insert(
                        channel_id,
                        ActiveChannelJob {
                            agent_key: agent_key.to_string(),
                            caller: caller.to_string(),
                            started_at_kst: now_kst_short(),
                        },
                    );
                }
                Ok(ChannelExecGuard {
                    _guard: guard,
                    channel_id,
                    active: self.active.clone(),
                })
            }
            Err(_) => Err(self.active_job(channel_id)),
        }
    }

    /// 채널 실행 락을 대기 후 획득합니다. 대기 중 취소되어도 대기열 카운트가 정확히 복구됩니다.
    pub async fn acquire(
        &self,
        channel_id: u64,
        agent_key: &str,
        caller: &str,
    ) -> ChannelExecGuard {
        let mutex = self.channel_mutex(channel_id);

        if let Ok(guard) = mutex.clone().try_lock_owned() {
            if let Ok(mut map) = self.active.write() {
                map.insert(
                    channel_id,
                    ActiveChannelJob {
                        agent_key: agent_key.to_string(),
                        caller: caller.to_string(),
                        started_at_kst: now_kst_short(),
                    },
                );
            }
            return ChannelExecGuard {
                _guard: guard,
                channel_id,
                active: self.active.clone(),
            };
        }

        if let Ok(mut q) = self.queued.write() {
            *q.entry(channel_id).or_insert(0) += 1;
        }
        let _q_guard = QueueCountGuard {
            channel_id,
            queued: self.queued.clone(),
        };

        let guard = mutex.lock_owned().await;
        if let Ok(mut map) = self.active.write() {
            map.insert(
                channel_id,
                ActiveChannelJob {
                    agent_key: agent_key.to_string(),
                    caller: caller.to_string(),
                    started_at_kst: now_kst_short(),
                },
            );
        }
        ChannelExecGuard {
            _guard: guard,
            channel_id,
            active: self.active.clone(),
        }
    }

    pub fn active_job(&self, channel_id: u64) -> Option<ActiveChannelJob> {
        self.active
            .read()
            .ok()
            .and_then(|map| map.get(&channel_id).cloned())
    }

    pub fn queued_count(&self, channel_id: u64) -> usize {
        self.queued
            .read()
            .ok()
            .and_then(|map| map.get(&channel_id).copied())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn test_same_channel_serializes_and_reports_active_job() {
        let gate = Arc::new(ChannelExecutionGate::new());
        let g1 = gate.acquire(100, "antigravity", "alice").await;

        let busy = gate.try_acquire(100, "codex", "alice");
        assert!(busy.is_err());
        let active = busy.err().flatten().expect("active job info expected");
        assert_eq!(active.agent_key, "antigravity");
        assert_eq!(active.caller, "alice");

        let gate_clone = gate.clone();
        let acquired_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag_clone = acquired_flag.clone();
        let waiter = tokio::spawn(async move {
            let g2 = gate_clone.acquire(100, "codex", "tester").await;
            flag_clone.store(true, std::sync::atomic::Ordering::SeqCst);
            let cur = gate_clone.active_job(100).unwrap();
            assert_eq!(cur.agent_key, "codex");
            drop(g2);
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!acquired_flag.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(gate.queued_count(100), 1);

        drop(g1);
        waiter.await.unwrap();
        assert!(acquired_flag.load(std::sync::atomic::Ordering::SeqCst));
        assert!(gate.active_job(100).is_none());
        assert_eq!(gate.queued_count(100), 0);
    }

    #[tokio::test]
    async fn test_different_channels_run_in_parallel() {
        let gate = ChannelExecutionGate::new();
        let g1 = gate.acquire(1, "antigravity", "alice").await;
        let g2 = gate.try_acquire(2, "opencode", "bob");
        assert!(g2.is_ok());
        assert_eq!(gate.active_job(1).unwrap().agent_key, "antigravity");
        assert_eq!(gate.active_job(2).unwrap().agent_key, "opencode");
        drop(g1);
        drop(g2);
    }
}
