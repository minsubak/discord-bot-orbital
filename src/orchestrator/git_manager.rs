use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;
use tokio::process::Command;
use tracing::{error, info};

static ATTACHMENT_MARKER: &str = "=== [사용자 첨부 파일 목록] ===";

static CODE_BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)```.*?```").unwrap());

static MENTION_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[@!&#]?\d+>").unwrap());

static PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:질문|요청|instruction|prompt|ask|/ask)\s*[:：\s]*").unwrap()
});

static BULLET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[•\-\*✓✅✔️]\s+|\d+\.\s+)(?:\*\*)?([^\n]+?)(?:\*\*)?$").unwrap()
});

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct GitCommitInfo {
    pub commit_sha: String,
    pub files: Vec<String>,
    pub agent: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct GitAutoCommitter {
    pub enabled: bool,
}

impl Default for GitAutoCommitter {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl GitAutoCommitter {
    #[allow(dead_code)]
    pub fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    /// 프롬프트에서 첨부파일 텍스트, 코드 블록, 멘션 등을 제거하고 순수 작업 요청 의도만 추출
    pub fn extract_clean_request(prompt: &str) -> String {
        if prompt.is_empty() {
            return "파일 수정 및 코드 작업".to_string();
        }

        let mut text = prompt;
        for marker in [
            ATTACHMENT_MARKER,
            "=== [Current Working Environment",
            "=== [Discord Channel Shared",
            "=== [Project Operational Rules",
        ] {
            if let Some(idx) = text.find(marker) {
                text = &text[..idx];
            }
        }

        if let Some(idx) = text.find("=== [Your Specific Task Directive] ===") {
            let part = &text[idx..];
            if let Some(instr_idx) = part.find("Instruction:") {
                text = &part[instr_idx + "Instruction:".len()..];
            }
        }

        let no_code = CODE_BLOCK_RE.replace_all(text, "");
        let no_mention = MENTION_RE.replace_all(&no_code, "");
        let lines: Vec<&str> = no_mention
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        let joined = lines.join(" ");
        let cleaned = PREFIX_RE.replace(&joined, "").trim().to_string();

        if cleaned.is_empty() {
            "파일 수정 및 코드 작업".to_string()
        } else {
            cleaned
        }
    }

    /// 에이전트 응답 본문에서 핵심 작업 내용 요약 라인을 추출
    pub fn extract_work_summary(response_text: Option<&str>) -> Vec<String> {
        let mut summaries = Vec::new();
        let text = match response_text {
            Some(t) if !t.is_empty() => t,
            _ => return summaries,
        };

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if trimmed.chars().all(|c| "━─-*=".contains(c)) {
                continue;
            }

            if let Some(caps) = BULLET_RE.captures(trimmed) {
                if let Some(m) = caps.get(1) {
                    let cleaned = m.as_str().replace(['`', '*'], "").trim().to_string();
                    if cleaned.len() >= 5 && !summaries.contains(&cleaned) {
                        summaries.push(cleaned);
                        if summaries.len() >= 3 {
                            break;
                        }
                    }
                }
            }
        }

        if summaries.is_empty() {
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty()
                    || trimmed.starts_with('#')
                    || trimmed.starts_with("```")
                    || trimmed.chars().all(|c| "━─-*=".contains(c))
                {
                    continue;
                }
                let cleaned = trimmed.replace(['`', '*'], "").trim().to_string();
                if cleaned.len() >= 5 {
                    if cleaned.chars().count() > 80 {
                        let short: String = cleaned.chars().take(77).collect();
                        summaries.push(format!("{}...", short));
                    } else {
                        summaries.push(cleaned);
                    }
                    if summaries.len() >= 2 {
                        break;
                    }
                }
            }
        }

        summaries
    }

    pub async fn is_git_repo(working_dir: &str) -> bool {
        let output = Command::new("git")
            .args(["-C", working_dir, "rev-parse", "--is-inside-work-tree"])
            .output()
            .await;
        matches!(output, Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
    }

    pub async fn get_changed_files(working_dir: &str) -> Vec<String> {
        let output = match Command::new("git")
            .args(["-C", working_dir, "status", "--porcelain"])
            .output()
            .await
        {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
            _ => return Vec::new(),
        };

        let mut files = Vec::new();
        for line in output.lines() {
            let trimmed = line.trim();
            if trimmed.len() >= 3 {
                let mut path_part = &trimmed[2..];
                path_part = path_part.trim();
                if let Some(idx) = path_part.rfind(" -> ") {
                    path_part = &path_part[idx + 4..];
                }
                let clean_path = path_part.trim_matches(['"', '\'']).trim();
                if !clean_path.is_empty() && !files.contains(&clean_path.to_string()) {
                    files.push(clean_path.to_string());
                }
            }
        }
        files
    }

    pub async fn auto_commit(
        &self,
        working_dir: &str,
        agent_name: &str,
        prompt: &str,
        response_text: Option<&str>,
    ) -> Option<GitCommitInfo> {
        if !self.enabled {
            return None;
        }

        if !Self::is_git_repo(working_dir).await {
            return None;
        }

        let changed_files = Self::get_changed_files(working_dir).await;
        if changed_files.is_empty() {
            return None;
        }

        // git add -A
        let add_res = Command::new("git")
            .args(["-C", working_dir, "add", "-A"])
            .status()
            .await;
        if !matches!(add_res, Ok(s) if s.success()) {
            error!("git add -A 실패");
            return None;
        }

        let clean_request = Self::extract_clean_request(prompt);
        let summaries = Self::extract_work_summary(response_text);

        // Subject
        let mut subject = if changed_files.len() == 1 {
            let base_name = Path::new(&changed_files[0])
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| changed_files[0].clone());
            format!("[{}] {}: {}", agent_name, base_name, clean_request)
        } else {
            format!("[{}] {}", agent_name, clean_request)
        };

        if subject.chars().count() > 72 {
            let short: String = subject.chars().take(69).collect();
            subject = format!("{}...", short);
        }

        // Body
        let mut body_lines = Vec::new();
        body_lines.push("• 작업 요약:".to_string());
        if !summaries.is_empty() {
            for s in &summaries {
                body_lines.push(format!("  - {}", s));
            }
        } else {
            for f in changed_files.iter().take(3) {
                body_lines.push(format!("  - {} 변경 및 반영", f));
            }
            if changed_files.len() > 3 {
                body_lines.push(format!("  - 외 {}개 파일 변경", changed_files.len() - 3));
            }
        }

        body_lines.push(format!("• 작업 사유: {}", clean_request));

        let mut file_list = Vec::new();
        for f in changed_files.iter().take(10) {
            file_list.push(format!("- {}", f));
        }
        if changed_files.len() > 10 {
            file_list.push(format!("- ... and {} more files", changed_files.len() - 10));
        }

        let commit_message = format!(
            "{}\n\n{}\n\nChanged Files:\n{}\n\nExecuted by Agent: @{}",
            subject,
            body_lines.join("\n"),
            file_list.join("\n"),
            agent_name
        );

        let commit_res = Command::new("git")
            .args(["-C", working_dir, "commit", "-m", &commit_message])
            .status()
            .await;
        if !matches!(commit_res, Ok(s) if s.success()) {
            error!("git commit 실패");
            return None;
        }

        let sha_output = Command::new("git")
            .args(["-C", working_dir, "rev-parse", "--short", "HEAD"])
            .output()
            .await;
        let sha = match sha_output {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            _ => "unknown".to_string(),
        };

        info!(
            "✅ [Git Auto-Commit] {} ({} files by @{})",
            sha,
            changed_files.len(),
            agent_name
        );

        Some(GitCommitInfo {
            commit_sha: sha,
            files: changed_files,
            agent: agent_name.to_string(),
            message: commit_message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_clean_request() {
        let raw = "ask: <@1000000000000000099> 로그 분석 및 오류 수정해줘\n=== [사용자 첨부 파일 목록] ===\n[첨부 파일: message.txt]\n```text\nserver crash\n```";
        let cleaned = GitAutoCommitter::extract_clean_request(raw);
        assert_eq!(cleaned, "로그 분석 및 오류 수정해줘");
    }

    #[test]
    fn test_extract_work_summary() {
        let resp = "### 작업 완료 보고\n• 로그인 API 예외 처리 로직 추가\n• 토큰 재발급 버그 수정\n\n```python\nprint(1)\n```";
        let summaries = GitAutoCommitter::extract_work_summary(Some(resp));
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0], "로그인 API 예외 처리 로직 추가");
        assert_eq!(summaries[1], "토큰 재발급 버그 수정");
    }
}
