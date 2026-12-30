use crate::adapters::AgentId;
use crate::bot::webhook::{FenceTracker, FenceTransition};
use crate::orchestrator::SafetyGuard;
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub const MAX_LEDGER_ENTRIES: usize = 20;
const MAX_CONCLUSION_CHARS: usize = 450;
const MAX_REQUEST_CHARS: usize = 200;
const MAX_GIT_STATUS_LINES: usize = 15;

/// 채널별 공유 작업 원장에 기록되는 단일 턴 요약 엔트리입니다.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HandoffEntry {
    pub seq: u64,
    pub timestamp_kst: String,
    pub agent: String,
    pub caller: String,
    pub request_summary: String,
    pub conclusion: String,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub commit_sha: Option<String>,
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

pub fn now_kst_short() -> String {
    (Utc::now() + ChronoDuration::hours(9))
        .format("%H:%M:%S")
        .to_string()
}

/// 코드블록을 제외하고 핵심 요약·결론 텍스트만 간결하게 추출합니다.
pub fn extract_concise_conclusion(response: &str, max_chars: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut tracker = FenceTracker::default();

    for raw in response.lines() {
        if tracker.feed(raw) != FenceTransition::Outside {
            continue;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("━━━") || trimmed.starts_with("-# ") {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim_start_matches('•')
            .trim_start_matches('-')
            .trim();
        if !cleaned.is_empty() {
            lines.push(cleaned.to_string());
        }
        if lines.len() >= 6 {
            break;
        }
    }

    let joined = lines.join(" / ");
    truncate_chars(&SafetyGuard::mask_secrets(&joined), max_chars)
}

/// 요청 문구를 원장 저장용으로 마스킹 및 축약합니다.
pub fn summarize_request(raw_request: &str) -> String {
    let single = raw_request.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&SafetyGuard::mask_secrets(&single), MAX_REQUEST_CHARS)
}

/// 대상 에이전트가 아직 보지 못한 **타 에이전트의 작업 내역(Delta)** 만 인계 블록으로 구성합니다.
/// 동일 에이전트 연속 턴 등 미열람 타 에이전트 기록이 없으면 None을 반환합니다(추가 토큰 0).
pub fn format_delta_handoff_block(
    target_agent: &str,
    ledger: &[HandoffEntry],
    last_seen_seq: u64,
    live_git_status: Option<&str>,
) -> Option<String> {
    let target_norm = target_agent.trim().to_lowercase();
    let unseen: Vec<&HandoffEntry> = ledger
        .iter()
        .filter(|e| e.seq > last_seen_seq && e.agent.to_lowercase() != target_norm)
        .collect();

    if unseen.is_empty() {
        return None;
    }

    let mut lines: Vec<String> = vec![
        "=== [Shared Workspace Handoff (Delta)] ===".to_string(),
        "네가 마지막으로 응답한 이후, 같은 채널의 다른 에이전트가 수행한 작업 요약입니다. \
         중복 작업이나 모순된 설계를 피하고 이 맥락 위에서 이어서 수행하세요."
            .to_string(),
    ];

    for entry in unseen {
        let display = AgentId::from_key(&entry.agent)
            .map(|id| id.spec().display_name)
            .unwrap_or(&entry.agent);
        let mut block = format!(
            "• [{} | #{} {}] 요청: {} | 결론: {}",
            entry.timestamp_kst, entry.seq, display, entry.request_summary, entry.conclusion
        );
        if !entry.changed_files.is_empty() {
            block.push_str(&format!(" | 변경 파일: {}", entry.changed_files.join(", ")));
        }
        if let Some(ref sha) = entry.commit_sha {
            block.push_str(&format!(" | 커밋: {}", sha));
        }
        lines.push(block);
    }

    if let Some(status) = live_git_status {
        let trimmed = status.trim();
        if !trimmed.is_empty() {
            lines.push(format!(
                "[현재 미커밋 git status]\n{}",
                trimmed
            ));
        }
    }

    Some(lines.join("\n"))
}

/// 원장에 새 턴 엔트리를 추가하고 크기 상한 및 작성 에이전트의 last_seen_seq를 갱신합니다.
pub fn append_handoff_entry(
    ledger: &mut Vec<HandoffEntry>,
    last_seen: &mut HashMap<String, u64>,
    mut entry: HandoffEntry,
) -> u64 {
    let next_seq = ledger.iter().map(|e| e.seq).max().unwrap_or(0) + 1;
    entry.seq = next_seq;
    entry.agent = entry.agent.trim().to_lowercase();
    let agent_key = entry.agent.clone();

    ledger.push(entry);
    if ledger.len() > MAX_LEDGER_ENTRIES {
        let drop_count = ledger.len() - MAX_LEDGER_ENTRIES;
        ledger.drain(0..drop_count);
    }
    last_seen.insert(agent_key, next_seq);
    next_seq
}

/// 작업 디렉토리의 현재 `git status --short` 요약과 변경 파일 목록을 비동기 조회합니다.
pub async fn collect_git_status_summary(working_dir: &str) -> (Vec<String>, Option<String>) {
    let dir = Path::new(working_dir);
    if !dir.is_dir() {
        return (Vec::new(), None);
    }

    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(["status", "--short"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let output = match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
        Ok(Ok(o)) if o.status.success() => o,
        _ => return (Vec::new(), None),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let raw_lines: Vec<&str> = stdout
        .lines()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty())
        .take(MAX_GIT_STATUS_LINES)
        .collect();

    if raw_lines.is_empty() {
        return (Vec::new(), None);
    }

    let files: Vec<String> = raw_lines
        .iter()
        .take(12)
        .filter_map(|line| line.get(3..).map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect();

    (files, Some(raw_lines.join("\n")))
}

/// 핸드오프 결론 기본 길이 상수를 사용한 편의 래퍼
pub fn default_conclusion(response: &str) -> String {
    extract_concise_conclusion(response, MAX_CONCLUSION_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_delta_handoff_only_injects_other_agent_unseen_turns() {
        let mut ledger = Vec::new();
        let mut last_seen = HashMap::new();

        append_handoff_entry(
            &mut ledger,
            &mut last_seen,
            HandoffEntry {
                seq: 0,
                timestamp_kst: "17:50:00".to_string(),
                agent: "antigravity".to_string(),
                caller: "alice".to_string(),
                request_summary: "설계 정리".to_string(),
                conclusion: "레지스트리 구조 확정".to_string(),
                changed_files: vec!["src/adapters/registry.rs".to_string()],
                commit_sha: Some("abc1234".to_string()),
            },
        );

        // 동일 에이전트(antigravity) 연속 턴에는 추가 주입 없음
        assert!(format_delta_handoff_block(
            "antigravity",
            &ledger,
            *last_seen.get("antigravity").unwrap_or(&0),
            None
        )
        .is_none());

        // 타 에이전트(codex)로 전환 시 직전 AGY 작업 내역이 Delta로 주입됨
        let delta = format_delta_handoff_block(
            "codex",
            &ledger,
            *last_seen.get("codex").unwrap_or(&0),
            Some(" M src/adapters/registry.rs"),
        )
        .expect("Codex 전환 시 Delta가 생성되어야 합니다");

        assert!(delta.contains("Shared Workspace Handoff (Delta)"));
        assert!(delta.contains("🪐 Antigravity"));
        assert!(delta.contains("레지스트리 구조 확정"));
        assert!(delta.contains("src/adapters/registry.rs"));
        assert!(delta.contains("abc1234"));
    }

    #[test]
    fn test_extract_concise_conclusion_skips_code_blocks() {
        let resp = "### 완료 요약\n핵심 수정 완료\n```rust\nfn main() {}\n```\n테스트 10/10 통과\n-# 서브텍스트";
        let out = extract_concise_conclusion(resp, 200);
        assert!(out.contains("완료 요약"));
        assert!(out.contains("핵심 수정 완료"));
        assert!(out.contains("테스트 10/10 통과"));
        assert!(!out.contains("fn main"));
        assert!(!out.contains("서브텍스트"));
    }

    #[test]
    fn test_extract_concise_conclusion_skips_nested_three_backtick_markdown_block() {
        let resp = "외부 도입 문장\n```markdown\n# 내부 제목\n```text\n중첩 로그\n```\n블록 내부 뒷내용 누수 금지\n```\n외부 결론 문장";
        let out = extract_concise_conclusion(resp, 200);
        assert!(out.contains("외부 도입 문장"));
        assert!(out.contains("외부 결론 문장"));
        assert!(!out.contains("내부 제목"));
        assert!(!out.contains("중첩 로그"));
        assert!(!out.contains("블록 내부 뒷내용 누수 금지"));
    }

    #[test]
    fn test_handoff_ledger_caps_max_entries() {
        let mut ledger = Vec::new();
        let mut last_seen = HashMap::new();
        for i in 0..25 {
            append_handoff_entry(
                &mut ledger,
                &mut last_seen,
                HandoffEntry {
                    seq: 0,
                    timestamp_kst: "18:00:00".to_string(),
                    agent: "codex".to_string(),
                    caller: "alice".to_string(),
                    request_summary: format!("req {}", i),
                    conclusion: "ok".to_string(),
                    changed_files: vec![],
                    commit_sha: None,
                },
            );
        }
        assert_eq!(ledger.len(), MAX_LEDGER_ENTRIES);
        assert_eq!(ledger.first().unwrap().seq, 6);
        assert_eq!(ledger.last().unwrap().seq, 25);
    }
}
