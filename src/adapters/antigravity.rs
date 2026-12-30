use super::models::{
    format_number, parse_token_usage, AgentEvent, AgentEventType, ExecutionContext,
};
use crate::orchestrator::ActiveTaskTracker;
use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::Sender;
use tracing::{debug, info, warn};

const HEADLESS_SSH_CONNECTION_FALLBACK: &str = "127.0.0.1 0 127.0.0.1 22";

/// 키링 미설치 헤드리스 systemd 환경에서 SSH 로그인으로 생성된
/// 통합 OAuth 토큰 파일(`antigravity-oauth-token-unified`)만 존재하는 경우
/// agy CLI가 해당 경로를 찾도록 `SSH_CONNECTION` 주입 필요 여부를 판별합니다.
fn should_inject_headless_ssh_env(
    home_dir: &Path,
    has_ssh_connection: bool,
    has_ssh_client: bool,
) -> bool {
    if has_ssh_connection || has_ssh_client {
        return false;
    }
    let cli_dir = home_dir.join(".gemini").join("antigravity-cli");
    let unified_token = cli_dir.join("antigravity-oauth-token-unified");
    let legacy_token = cli_dir.join("antigravity-oauth-token");
    unified_token.is_file() && !legacy_token.is_file()
}

fn format_tool_param(tool_name: &str, params: &Value) -> String {
    let raw = if let Some(cmd) = params.get("CommandLine").and_then(|v| v.as_str()) {
        cmd.to_string()
    } else if let Some(path) = params.get("Path").and_then(|v| v.as_str()) {
        path.to_string()
    } else if let Some(abs_path) = params.get("AbsolutePath").and_then(|v| v.as_str()) {
        abs_path.to_string()
    } else if let Some(target) = params.get("TargetFile").and_then(|v| v.as_str()) {
        target.to_string()
    } else if let Some(query) = params.get("query").and_then(|v| v.as_str()) {
        query.to_string()
    } else {
        serde_json::to_string(params).unwrap_or_default()
    };

    let truncated = if raw.chars().count() > 100 {
        let mut s: String = raw.chars().take(97).collect();
        s.push_str("...");
        s
    } else {
        raw
    };

    let formatted = if truncated.contains('`') {
        format!("\"{}\"", truncated.replace('`', "'"))
    } else {
        format!("`{}`", truncated)
    };

    format!("⚙️ **[Tool 실행]** `{}`: {}", tool_name, formatted)
}

pub struct AntigravityAdapter {
    bin_path: String,
    default_model: Option<String>,
    task_tracker: Arc<ActiveTaskTracker>,
}

impl AntigravityAdapter {
    pub fn new(
        bin_path: impl Into<String>,
        default_model: Option<String>,
        task_tracker: Arc<ActiveTaskTracker>,
    ) -> Self {
        Self {
            bin_path: bin_path.into(),
            default_model: default_model.filter(|s| !s.trim().is_empty()),
            task_tracker,
        }
    }

    pub async fn run_stream(
        &self,
        prompt: &str,
        ctx: &ExecutionContext,
        tx: Sender<AgentEvent>,
    ) -> Result<()> {
        let _task_guard = self.task_tracker.acquire();
        let mut cmd = Command::new(&self.bin_path);

        // 세션 재개인 경우 --conversation 플래그 전달
        if let Some(ref session_id) = ctx.session_id {
            if !session_id.is_empty() {
                cmd.args(["--conversation", session_id]);
            }
        }

        let selected_model = ctx
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self.default_model.as_deref());
        if let Some(model) = selected_model {
            cmd.args(["--model", model]);
        }

        cmd.args([
            "-p",
            prompt,
            "--dangerously-skip-permissions",
            "--output-format",
            "stream-json",
        ]);

        let working_dir = Path::new(&ctx.working_dir);
        if working_dir.is_dir() {
            cmd.current_dir(working_dir);
        } else {
            warn!(
                "⚠️ 작업 디렉토리 부재: {:?}, 기본 디렉토리로 fallback",
                working_dir
            );
        }

        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        // 헤드리스 systemd 환경에서 통합 OAuth 토큰(-unified)만 존재하면 agy 자식 프로세스에 SSH_CONNECTION 자동 보정
        let home_dir = std::env::var("HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(std::path::PathBuf::from);
        if let Some(ref home) = home_dir {
            let has_ssh_conn = std::env::var_os("SSH_CONNECTION")
                .map(|v| !v.is_empty())
                .unwrap_or(false);
            let has_ssh_client = std::env::var_os("SSH_CLIENT")
                .map(|v| !v.is_empty())
                .unwrap_or(false);
            if should_inject_headless_ssh_env(home, has_ssh_conn, has_ssh_client) {
                debug!(
                    "🔑 [AGY 인증 보정] 통합 OAuth 토큰(-unified) 감지 → 자식 프로세스에 SSH_CONNECTION 폴백 주입"
                );
                cmd.env("SSH_CONNECTION", HEADLESS_SSH_CONNECTION_FALLBACK);
            }
        }

        info!(
            "🚀 [AGY CLI 실행] 세션: {:?}, 모델: {:?}, 작업경로: {}",
            ctx.session_id, selected_model, ctx.working_dir
        );

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let err_msg = format!(
                    "❌ **[AGY 실행 실패]** 바이너리('{}') 실행 불가: {}",
                    self.bin_path, e
                );
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Error,
                        err_msg.clone(),
                        "antigravity",
                    ))
                    .await;
                return Err(anyhow::anyhow!(err_msg));
            }
        };

        let stdout = child.stdout.take().context("STDOUT 캡처 실패")?;
        let stderr = child.stderr.take().context("STDERR 캡처 실패")?;

        // STDERR 수집 태스크 (비정상 종료 시 에러 원인 리포트용)
        let stderr_task = tokio::spawn(async move {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            let mut collected = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    debug!("[AGY STDERR] {}", line);
                    if collected.len() < 20 {
                        collected.push(line);
                    }
                }
            }
            collected.join("\n")
        });

        let mut reader = BufReader::new(stdout).lines();
        let mut reported_session_id = ctx.session_id.clone();

        while let Some(line) = reader.next_line().await? {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Ok(json) = serde_json::from_str::<Value>(trimmed) {
                // 1. conversation_id 감지
                if let Some(conv_id) = json.get("conversation_id").and_then(|v| v.as_str()) {
                    if reported_session_id.as_deref() != Some(conv_id) {
                        reported_session_id = Some(conv_id.to_string());
                        let _ = tx
                            .send(AgentEvent::new(
                                AgentEventType::SessionId,
                                conv_id,
                                "antigravity",
                            ))
                            .await;
                    }
                }

                // 2. step_update 이벤트 감지
                if let Some(step) = json.get("step_update") {
                    let step_type = step.get("step_type").and_then(|v| v.as_str()).unwrap_or("");
                    let state = step.get("state").and_then(|v| v.as_str()).unwrap_or("");

                    if step_type == "agent_response" {
                        if let Some(text_delta) = step.get("text_delta").and_then(|v| v.as_str()) {
                            if !text_delta.is_empty() {
                                let _ = tx
                                    .send(AgentEvent::new(
                                        AgentEventType::Chunk,
                                        text_delta,
                                        "antigravity",
                                    ))
                                    .await;
                            }
                        }

                        if state == "DONE" {
                            let duration = step
                                .get("duration_seconds")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0);
                            if let Some(usage) = step.get("usage") {
                                let token_usage = parse_token_usage(usage);
                                if token_usage.thinking_tokens > 0 {
                                    let _ = tx
                                        .send(AgentEvent::new(
                                            AgentEventType::Thinking,
                                            format!(
                                                "🧠 **[Thinking 추론 완료]** {} tokens ({:.2}s)",
                                                format_number(token_usage.thinking_tokens),
                                                duration
                                            ),
                                            "antigravity",
                                        ))
                                        .await;
                                }
                                if token_usage.total_tokens > 0 {
                                    let _ = tx
                                        .send(AgentEvent::usage(token_usage, "antigravity"))
                                        .await;
                                }
                            }
                        }
                    } else if step_type == "tool" {
                        let tool_name = step
                            .get("tool_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("tool");
                        if state == "ACTIVE" {
                            let params = step
                                .get("tool_info")
                                .and_then(|ti| ti.get("parameters"))
                                .unwrap_or(&Value::Null);
                            let log_msg = format_tool_param(tool_name, params);
                            let _ = tx
                                .send(AgentEvent::new(
                                    AgentEventType::ToolUse,
                                    log_msg,
                                    "antigravity",
                                ))
                                .await;
                        } else if state == "DONE" {
                            let duration = step
                                .get("duration_seconds")
                                .and_then(|v| v.as_f64())
                                .unwrap_or(0.0);
                            let _ = tx
                                .send(AgentEvent::new(
                                    AgentEventType::ToolResult,
                                    format!(
                                        "✔️ **[Tool 완료]** `{}` ({:.2}s)",
                                        tool_name, duration
                                    ),
                                    "antigravity",
                                ))
                                .await;
                        }
                    }
                } else if json.get("event").and_then(|v| v.as_str()) == Some("result") {
                    if let Some(result) = json.get("result") {
                        if let Some(usage) = result.get("usage") {
                            let token_usage = parse_token_usage(usage);
                            if token_usage.total_tokens > 0 {
                                let _ =
                                    tx.send(AgentEvent::usage(token_usage, "antigravity")).await;
                            }
                        }
                        if result.get("status").and_then(|v| v.as_str()) == Some("ERROR") {
                            if let Some(err_text) = result.get("error").and_then(|v| v.as_str()) {
                                if !err_text.trim().is_empty() {
                                    let _ = tx
                                        .send(AgentEvent::new(
                                            AgentEventType::Error,
                                            format!("❌ **[AGY 오류]** {}", err_text.trim()),
                                            "antigravity",
                                        ))
                                        .await;
                                }
                            }
                        }
                    }
                }
            } else {
                // 비 JSON 일반 텍스트 라인 fallback
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Chunk,
                        format!("{}\n", trimmed),
                        "antigravity",
                    ))
                    .await;
            }
        }

        let status = child.wait().await?;
        let stderr_output = stderr_task.await.unwrap_or_default();
        if !status.success() {
            let code = status.code().unwrap_or(-1);
            warn!(
                "⚠️ [AGY 프로세스 종료 코드 비정상: {}] stderr: {}",
                code, stderr_output
            );
            let detail = if stderr_output.trim().is_empty() {
                format!("❌ **[AGY 비정상 종료]** Exit code: {}", code)
            } else {
                let truncated: String = stderr_output.trim().chars().take(600).collect();
                format!("❌ **[AGY 비정상 종료 (Exit {})]**\n{}", code, truncated)
            };
            let _ = tx
                .send(AgentEvent::new(
                    AgentEventType::Error,
                    detail,
                    "antigravity",
                ))
                .await;
        }

        let _ = tx
            .send(AgentEvent::new(
                AgentEventType::Done,
                String::new(),
                "antigravity",
            ))
            .await;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_format_tool_param_command() {
        let p = json!({ "CommandLine": "cargo build --release" });
        let out = format_tool_param("run_command", &p);
        assert_eq!(
            out,
            "⚙️ **[Tool 실행]** `run_command`: `cargo build --release`"
        );
    }

    #[test]
    fn test_format_tool_param_path() {
        let p = json!({ "Path": "/workspace/orbital-rs/src/main.rs" });
        let out = format_tool_param("read_file", &p);
        assert_eq!(
            out,
            "⚙️ **[Tool 실행]** `read_file`: `/workspace/orbital-rs/src/main.rs`"
        );
    }

    #[test]
    fn test_format_tool_param_with_backtick() {
        let p = json!({ "CommandLine": "echo `date`" });
        let out = format_tool_param("run_command", &p);
        assert_eq!(out, "⚙️ **[Tool 실행]** `run_command`: \"echo 'date'\"");
    }

    #[test]
    fn test_should_inject_headless_ssh_env() {
        let base = std::env::temp_dir().join(format!("orbital_agy_ssh_{}", uuid::Uuid::new_v4()));
        let cli_dir = base.join(".gemini").join("antigravity-cli");
        std::fs::create_dir_all(&cli_dir).unwrap();

        // 1. 토큰 파일이 전혀 없는 경우 → false
        assert!(!should_inject_headless_ssh_env(&base, false, false));

        // 2. 통합 토큰(-unified)만 존재 + SSH 환경변수 없음 → true
        let unified = cli_dir.join("antigravity-oauth-token-unified");
        std::fs::write(&unified, b"").unwrap();
        assert!(should_inject_headless_ssh_env(&base, false, false));

        // 3. SSH_CONNECTION 또는 SSH_CLIENT가 이미 존재 → false
        assert!(!should_inject_headless_ssh_env(&base, true, false));
        assert!(!should_inject_headless_ssh_env(&base, false, true));

        // 4. 기본 토큰(antigravity-oauth-token)도 존재 → false
        let legacy = cli_dir.join("antigravity-oauth-token");
        std::fs::write(&legacy, b"").unwrap();
        assert!(!should_inject_headless_ssh_env(&base, false, false));

        let _ = std::fs::remove_dir_all(&base);
    }
}
