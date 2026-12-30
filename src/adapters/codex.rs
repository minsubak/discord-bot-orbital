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
use tracing::{debug, info};

pub struct CodexAdapter {
    bin_path: String,
    default_model: Option<String>,
    task_tracker: Arc<ActiveTaskTracker>,
}

impl CodexAdapter {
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

        if !ctx.working_dir.is_empty() {
            cmd.args(["-C", &ctx.working_dir]);
        }

        let model_opt = ctx
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self.default_model.as_deref());

        if let Some(ref session_id) = ctx.session_id {
            if !session_id.is_empty() {
                cmd.args(["exec", "resume"]);
                if let Some(model) = model_opt {
                    cmd.args(["-m", model]);
                }
                cmd.args([
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--json",
                    session_id,
                    prompt,
                ]);
            } else {
                cmd.arg("exec");
                if let Some(model) = model_opt {
                    cmd.args(["-m", model]);
                }
                cmd.args([
                    prompt,
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--json",
                ]);
            }
        } else {
            cmd.arg("exec");
            if let Some(model) = model_opt {
                cmd.args(["-m", model]);
            }
            cmd.args([
                prompt,
                "--dangerously-bypass-approvals-and-sandbox",
                "--json",
            ]);
        }

        let working_dir = Path::new(&ctx.working_dir);
        if working_dir.is_dir() {
            cmd.current_dir(working_dir);
        }

        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        info!(
            "🚀 [CODEX CLI 실행] 세션: {:?}, 모델: {:?}, 작업경로: {}",
            ctx.session_id, model_opt, ctx.working_dir
        );

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let err_msg = format!(
                    "❌ **[Codex 실행 실패]** 바이너리('{}') 실행 불가: {}",
                    self.bin_path, e
                );
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Error,
                        err_msg.clone(),
                        "codex",
                    ))
                    .await;
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Done,
                        String::new(),
                        "codex",
                    ))
                    .await;
                return Err(anyhow::anyhow!(err_msg));
            }
        };

        let stdout = child.stdout.take().context("STDOUT 캡처 실패")?;
        let stderr = child.stderr.take().context("STDERR 캡처 실패")?;

        // STDERR 로깅
        tokio::spawn(async move {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    debug!("[CODEX STDERR] {}", line);
                }
            }
        });

        let mut reader = BufReader::new(stdout).lines();
        let mut reported_session_id = ctx.session_id.clone();

        while let Some(line) = reader.next_line().await? {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Ok(json) = serde_json::from_str::<Value>(trimmed) {
                // 1. session_id 감지
                let sess_id = json
                    .get("session_id")
                    .or_else(|| json.get("thread_id"))
                    .and_then(|v| v.as_str());
                if let Some(sid) = sess_id {
                    if reported_session_id.as_deref() != Some(sid) {
                        reported_session_id = Some(sid.to_string());
                        let _ = tx
                            .send(AgentEvent::new(AgentEventType::SessionId, sid, "codex"))
                            .await;
                    }
                }

                // 2. 이벤트 유형별 상세 처리
                let event_type = json.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match event_type {
                    "item.started" => {
                        if let Some(item) = json.get("item") {
                            if item.get("type").and_then(|v| v.as_str())
                                == Some("command_execution")
                            {
                                let cmd =
                                    item.get("command").and_then(|v| v.as_str()).unwrap_or("");
                                let formatted_cmd = if cmd.contains('`') {
                                    format!("\"{}\"", cmd.replace('`', "'"))
                                } else {
                                    format!("`{}`", cmd)
                                };
                                let _ = tx
                                    .send(AgentEvent::new(
                                        AgentEventType::ToolUse,
                                        format!("⚙️ **[명령어 실행]** {}", formatted_cmd),
                                        "codex",
                                    ))
                                    .await;
                            }
                        }
                    }
                    "item.completed" => {
                        if let Some(item) = json.get("item") {
                            let item_sub_type =
                                item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            if item_sub_type == "command_execution" {
                                let cmd =
                                    item.get("command").and_then(|v| v.as_str()).unwrap_or("");
                                let exit_code =
                                    item.get("exit_code").and_then(|v| v.as_i64()).unwrap_or(0);
                                let _ = tx
                                    .send(AgentEvent::new(
                                        AgentEventType::ToolResult,
                                        format!(
                                            "✔️ **[명령어 완료]** `{}` (Exit: {})",
                                            cmd, exit_code
                                        ),
                                        "codex",
                                    ))
                                    .await;
                            } else if item_sub_type == "agent_message" {
                                if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                                    let _ = tx
                                        .send(AgentEvent::new(AgentEventType::Chunk, text, "codex"))
                                        .await;
                                }
                            }
                        }
                    }
                    "turn.completed" => {
                        if let Some(usage) = json.get("usage") {
                            let token_usage = parse_token_usage(usage);
                            if token_usage.thinking_tokens > 0 {
                                let _ = tx
                                    .send(AgentEvent::new(
                                        AgentEventType::Thinking,
                                        format!(
                                            "🧠 **[Codex 추론 완료]** {} reasoning tokens",
                                            format_number(token_usage.thinking_tokens)
                                        ),
                                        "codex",
                                    ))
                                    .await;
                            }
                            if token_usage.total_tokens > 0 {
                                let _ = tx.send(AgentEvent::usage(token_usage, "codex")).await;
                            }
                        }
                    }
                    "event_msg" => {
                        if let Some(payload) = json.get("payload") {
                            let p_type = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
                            if p_type == "token_count" {
                                if let Some(info) = payload.get("info") {
                                    if let Some(last_usage) = info.get("last_token_usage") {
                                        let token_usage = parse_token_usage(last_usage);
                                        if token_usage.thinking_tokens > 0 {
                                            let _ = tx
                                                .send(AgentEvent::new(
                                                    AgentEventType::Thinking,
                                                    format!(
                                                        "🧠 **[Codex 추론 완료]** {} reasoning tokens",
                                                        format_number(token_usage.thinking_tokens)
                                                    ),
                                                    "codex",
                                                ))
                                                .await;
                                        }
                                        if token_usage.total_tokens > 0 {
                                            let _ = tx
                                                .send(AgentEvent::usage(token_usage, "codex"))
                                                .await;
                                        }
                                    }
                                }
                            } else if p_type == "task_complete" {
                                if let Some(err) = payload.get("error") {
                                    let err_msg = err
                                        .get("message")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("Codex 실행 오류");
                                    let _ = tx
                                        .send(AgentEvent::new(
                                            AgentEventType::Error,
                                            format!("⚠️ **[Codex 오류]** {}", err_msg),
                                            "codex",
                                        ))
                                        .await;
                                }
                            }
                        }
                    }
                    "token_usage_record" => {
                        if let Some(payload) = json.get("payload") {
                            let usage = payload
                                .get("turn_token_usage")
                                .or_else(|| payload.get("usage"));
                            if let Some(u) = usage {
                                let token_usage = parse_token_usage(u);
                                if token_usage.total_tokens > 0 {
                                    let _ = tx.send(AgentEvent::usage(token_usage, "codex")).await;
                                }
                            }
                        }
                    }
                    "turn.failed" | "error" => {
                        let err_msg = json
                            .get("error")
                            .and_then(|e| {
                                e.get("message")
                                    .and_then(|v| v.as_str())
                                    .or_else(|| e.as_str())
                            })
                            .or_else(|| json.get("message").and_then(|v| v.as_str()))
                            .unwrap_or("Codex 실행 중 오류 발생");
                        let _ = tx
                            .send(AgentEvent::new(
                                AgentEventType::Error,
                                format!("⚠️ **[Codex 오류]** {}", err_msg),
                                "codex",
                            ))
                            .await;
                    }
                    "agent_message" | "message" => {
                        if let Some(content) = json.get("content").and_then(|v| v.as_str()) {
                            let _ = tx
                                .send(AgentEvent::new(AgentEventType::Chunk, content, "codex"))
                                .await;
                        }
                    }
                    "tool_call" => {
                        if let Some(tool) = json.get("tool").and_then(|v| v.as_str()) {
                            let _ = tx
                                .send(AgentEvent::new(
                                    AgentEventType::ToolUse,
                                    format!("⚡ `{}` 실행 중...", tool),
                                    "codex",
                                ))
                                .await;
                        }
                    }
                    _ => {}
                }
            } else {
                // 일반 텍스트 라인 fallback
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Chunk,
                        format!("{}\n", trimmed),
                        "codex",
                    ))
                    .await;
            }
        }

        let _ = child.wait().await;

        let _ = tx
            .send(AgentEvent::new(
                AgentEventType::Done,
                String::new(),
                "codex",
            ))
            .await;

        Ok(())
    }
}
