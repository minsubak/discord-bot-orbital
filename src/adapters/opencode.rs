use super::models::{AgentEvent, AgentEventType, ExecutionContext, TokenUsage};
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

const MAX_REASONING_CHARS: usize = 400;
const MAX_TOOL_LABEL_CHARS: usize = 100;

/// OpenCode 1.18+ `step_finish` 이벤트의 `part.tokens` JSON을 공통 `TokenUsage`로 변환합니다.
fn parse_opencode_tokens(val: &Value) -> TokenUsage {
    let input = val.get("input").and_then(|v| v.as_u64()).unwrap_or(0);
    let output = val.get("output").and_then(|v| v.as_u64()).unwrap_or(0);
    let reasoning = val.get("reasoning").and_then(|v| v.as_u64()).unwrap_or(0);
    let cache_read = val
        .get("cache")
        .and_then(|c| c.get("read"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let total = val
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(input + output + reasoning);

    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: total,
        thinking_tokens: reasoning,
        cache_read_tokens: cache_read,
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars.saturating_sub(3)).collect();
    format!("{}...", prefix)
}

fn format_inline_label(raw: &str) -> String {
    let truncated = truncate_chars(raw, MAX_TOOL_LABEL_CHARS);
    if truncated.contains('`') {
        format!("\"{}\"", truncated.replace('`', "'"))
    } else {
        format!("`{}`", truncated)
    }
}

/// 단일 JSONL 라인을 파싱해 `(감지된 sessionID, 발생한 AgentEvent 목록, 누적용 TokenUsage)`를 반환합니다.
fn parse_opencode_event_line(line: &str) -> (Option<String>, Vec<AgentEvent>, Option<TokenUsage>) {
    let Ok(json) = serde_json::from_str::<Value>(line) else {
        return (None, Vec::new(), None);
    };

    let session_id = json
        .get("sessionID")
        .or_else(|| json.get("session_id"))
        .or_else(|| json.get("part").and_then(|p| p.get("sessionID")))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    let mut events = Vec::new();
    let mut step_usage = None;

    let event_type = json.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match event_type {
        "text" => {
            if let Some(text) = json
                .get("part")
                .and_then(|p| p.get("text"))
                .and_then(|v| v.as_str())
                .or_else(|| json.get("text").and_then(|v| v.as_str()))
            {
                if !text.is_empty() {
                    events.push(AgentEvent::new(AgentEventType::Chunk, text, "opencode"));
                }
            }
        }
        "reasoning" => {
            if let Some(text) = json
                .get("part")
                .and_then(|p| p.get("text"))
                .and_then(|v| v.as_str())
                .or_else(|| json.get("text").and_then(|v| v.as_str()))
            {
                let summary = truncate_chars(text, MAX_REASONING_CHARS);
                if !summary.is_empty() {
                    events.push(AgentEvent::new(
                        AgentEventType::Thinking,
                        format!("🧠 **[OpenCode 추론]** {}", summary),
                        "opencode",
                    ));
                }
            }
        }
        "tool_use" => {
            if let Some(part) = json.get("part") {
                let tool = part.get("tool").and_then(|v| v.as_str()).unwrap_or("tool");
                let state = part.get("state");
                let status = state
                    .and_then(|s| s.get("status"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("running");
                let title_or_input = state
                    .and_then(|s| s.get("title").and_then(|v| v.as_str()))
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        state
                            .and_then(|s| s.get("input"))
                            .and_then(|i| {
                                i.get("command")
                                    .or_else(|| i.get("filePath"))
                                    .or_else(|| i.get("path"))
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string())
                                    .or_else(|| Some(i.to_string()))
                            })
                    })
                    .unwrap_or_default();
                let formatted = if title_or_input.is_empty() {
                    String::new()
                } else {
                    format!(": {}", format_inline_label(&title_or_input))
                };

                match status {
                    "completed" => {
                        let exit_opt = state
                            .and_then(|s| s.get("metadata"))
                            .and_then(|m| m.get("exit"))
                            .and_then(|v| v.as_i64());
                        let exit_suffix = exit_opt
                            .map(|code| format!(" (Exit: {})", code))
                            .unwrap_or_default();
                        events.push(AgentEvent::new(
                            AgentEventType::ToolResult,
                            format!("✔️ **[Tool 완료]** `{}`{}{}", tool, formatted, exit_suffix),
                            "opencode",
                        ));
                    }
                    "error" => {
                        let err_text = state
                            .and_then(|s| s.get("error").or_else(|| s.get("output")))
                            .and_then(|v| v.as_str())
                            .unwrap_or("도구 실행 오류");
                        events.push(AgentEvent::new(
                            AgentEventType::Error,
                            format!(
                                "⚠️ **[Tool 오류]** `{}`{}: {}",
                                tool,
                                formatted,
                                truncate_chars(err_text, 240)
                            ),
                            "opencode",
                        ));
                    }
                    _ => {
                        events.push(AgentEvent::new(
                            AgentEventType::ToolUse,
                            format!("⚙️ **[Tool 실행]** `{}`{}", tool, formatted),
                            "opencode",
                        ));
                    }
                }
            }
        }
        "step_finish" => {
            if let Some(tokens) = json.get("part").and_then(|p| p.get("tokens")) {
                let usage = parse_opencode_tokens(tokens);
                if usage.total_tokens > 0 {
                    step_usage = Some(usage);
                }
            }
        }
        "error" => {
            let err_obj = json.get("error");
            let msg = err_obj
                .and_then(|e| {
                    e.get("data")
                        .and_then(|d| d.get("message"))
                        .and_then(|v| v.as_str())
                })
                .or_else(|| {
                    err_obj.and_then(|e| e.get("message").and_then(|v| v.as_str()))
                })
                .or_else(|| json.get("message").and_then(|v| v.as_str()))
                .or_else(|| err_obj.and_then(|e| e.get("name").and_then(|v| v.as_str())))
                .unwrap_or("OpenCode 실행 오류");

            let lower = msg.to_lowercase();
            let hint = if lower.contains("unexpected server error")
                || lower.contains("model")
                || lower.contains("provider")
            {
                "\n-# 팁: 채널에서 /session model agent:OpenCode model:opencode/big-pickle 또는 .env의 OPENCODE_MODEL을 지정해 보세요."
            } else {
                ""
            };
            events.push(AgentEvent::new(
                AgentEventType::Error,
                format!("⚠️ **[OpenCode 오류]** {}{}", msg, hint),
                "opencode",
            ));
        }
        _ => {}
    }

    (session_id, events, step_usage)
}

pub struct OpenCodeAdapter {
    bin_path: String,
    default_model: Option<String>,
    task_tracker: Arc<ActiveTaskTracker>,
}

impl OpenCodeAdapter {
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
        cmd.args(["run", "--format", "json", "--auto"]);

        let working_dir = Path::new(&ctx.working_dir);
        if !ctx.working_dir.is_empty() && working_dir.is_dir() {
            cmd.args(["--dir", &ctx.working_dir]);
            cmd.current_dir(working_dir);
        } else if !ctx.working_dir.is_empty() {
            warn!(
                "⚠️ [OpenCode] 작업 디렉토리 부재: {:?}, 기본 디렉토리로 fallback",
                working_dir
            );
        }

        if let Some(ref session_id) = ctx.session_id {
            if !session_id.trim().is_empty() {
                cmd.args(["-s", session_id.trim()]);
            }
        }

        let selected_model = ctx
            .model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(self.default_model.as_deref());
        if let Some(model) = selected_model {
            cmd.args(["-m", model]);
        }

        cmd.args(["--", prompt]);
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        info!(
            "🚀 [OPENCODE CLI 실행] 세션: {:?}, 모델: {:?}, 작업경로: {}",
            ctx.session_id, selected_model, ctx.working_dir
        );

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let err_msg = format!(
                    "❌ **[OpenCode 실행 실패]** 바이너리('{}') 실행 불가: {}",
                    self.bin_path, e
                );
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Error,
                        err_msg.clone(),
                        "opencode",
                    ))
                    .await;
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Done,
                        String::new(),
                        "opencode",
                    ))
                    .await;
                return Err(anyhow::anyhow!(err_msg));
            }
        };

        let stdout = child.stdout.take().context("STDOUT 캡처 실패")?;
        let stderr = child.stderr.take().context("STDERR 캡처 실패")?;

        // STDERR 수집 (비정상 종료 시 진단용)
        let stderr_handle = tokio::spawn(async move {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            let mut collected: Vec<String> = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    debug!("[OPENCODE STDERR] {}", line);
                    if collected.len() < 20 {
                        collected.push(line);
                    }
                }
            }
            collected.join("\n")
        });

        let mut reader = BufReader::new(stdout).lines();
        let mut reported_session_id = ctx.session_id.clone();
        let mut accumulated = TokenUsage::default();
        let mut emitted_chunk = false;

        while let Some(line) = reader.next_line().await? {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            if trimmed.starts_with('{') {
                let (sid_opt, events, step_usage) = parse_opencode_event_line(trimmed);
                if let Some(sid) = sid_opt {
                    if reported_session_id.as_deref() != Some(sid.as_str()) {
                        reported_session_id = Some(sid.clone());
                        let _ = tx
                            .send(AgentEvent::new(AgentEventType::SessionId, sid, "opencode"))
                            .await;
                    }
                }
                for ev in events {
                    if ev.event_type == AgentEventType::Chunk {
                        emitted_chunk = true;
                    }
                    let _ = tx.send(ev).await;
                }
                if let Some(u) = step_usage {
                    accumulated.input_tokens += u.input_tokens;
                    accumulated.output_tokens += u.output_tokens;
                    accumulated.total_tokens += u.total_tokens;
                    accumulated.thinking_tokens += u.thinking_tokens;
                    accumulated.cache_read_tokens += u.cache_read_tokens;
                }
            } else {
                // JSONL이 아닌 일반 텍스트 라인 fallback
                emitted_chunk = true;
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Chunk,
                        format!("{}\n", trimmed),
                        "opencode",
                    ))
                    .await;
            }
        }

        let status = child.wait().await;
        let stderr_text = stderr_handle.await.unwrap_or_default();

        if accumulated.total_tokens > 0 {
            let _ = tx.send(AgentEvent::usage(accumulated, "opencode")).await;
        }

        if let Ok(exit_status) = status {
            if !exit_status.success() && !emitted_chunk {
                let detail = if stderr_text.trim().is_empty() {
                    format!("종료 코드: {:?}", exit_status.code())
                } else {
                    truncate_chars(&stderr_text, 400)
                };
                let _ = tx
                    .send(AgentEvent::new(
                        AgentEventType::Error,
                        format!("⚠️ **[OpenCode 비정상 종료]** {}", detail),
                        "opencode",
                    ))
                    .await;
            }
        }

        let _ = tx
            .send(AgentEvent::new(
                AgentEventType::Done,
                String::new(),
                "opencode",
            ))
            .await;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_opencode_text_and_session_id() {
        let line = r#"{"type":"text","timestamp":1,"sessionID":"ses_abc123","part":{"type":"text","text":"OK"}}"#;
        let (sid, events, usage) = parse_opencode_event_line(line);
        assert_eq!(sid.as_deref(), Some("ses_abc123"));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, AgentEventType::Chunk);
        assert_eq!(events[0].content, "OK");
        assert!(usage.is_none());
    }

    #[test]
    fn test_parse_opencode_reasoning_event() {
        let line = r#"{"type":"reasoning","sessionID":"ses_abc123","part":{"type":"reasoning","text":"명령어를 실행합니다."}}"#;
        let (_sid, events, _usage) = parse_opencode_event_line(line);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, AgentEventType::Thinking);
        assert!(events[0].content.contains("OpenCode 추론"));
        assert!(events[0].content.contains("명령어를 실행합니다."));
    }

    #[test]
    fn test_parse_opencode_tool_use_completed_and_error() {
        let ok_line = r#"{"type":"tool_use","sessionID":"ses_1","part":{"type":"tool","tool":"bash","state":{"status":"completed","input":{"command":"echo hi"},"metadata":{"exit":0},"title":"echo hi"}}}"#;
        let (_sid, events, _u) = parse_opencode_event_line(ok_line);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, AgentEventType::ToolResult);
        assert!(events[0].content.contains("bash"));
        assert!(events[0].content.contains("Exit: 0"));

        let err_line = r#"{"type":"tool_use","sessionID":"ses_1","part":{"type":"tool","tool":"bash","state":{"status":"error","title":"bad cmd","error":"permission denied"}}}"#;
        let (_sid2, err_events, _u2) = parse_opencode_event_line(err_line);
        assert_eq!(err_events.len(), 1);
        assert_eq!(err_events[0].event_type, AgentEventType::Error);
        assert!(err_events[0].content.contains("permission denied"));
    }

    #[test]
    fn test_parse_opencode_step_finish_tokens_and_error_event() {
        let finish_line = r#"{"type":"step_finish","sessionID":"ses_1","part":{"reason":"stop","type":"step-finish","tokens":{"total":23965,"input":19699,"output":47,"reasoning":123,"cache":{"write":0,"read":4096}}}}"#;
        let (_sid, events, usage) = parse_opencode_event_line(finish_line);
        assert!(events.is_empty());
        let u = usage.expect("token usage must be parsed");
        assert_eq!(u.total_tokens, 23965);
        assert_eq!(u.input_tokens, 19699);
        assert_eq!(u.output_tokens, 47);
        assert_eq!(u.thinking_tokens, 123);
        assert_eq!(u.cache_read_tokens, 4096);

        let err_line = r#"{"type":"error","sessionID":"ses_1","error":{"name":"UnknownError","data":{"message":"Unexpected server error."}}}"#;
        let (sid, err_events, _u) = parse_opencode_event_line(err_line);
        assert_eq!(sid.as_deref(), Some("ses_1"));
        assert_eq!(err_events.len(), 1);
        assert_eq!(err_events[0].event_type, AgentEventType::Error);
        assert!(err_events[0].content.contains("/session model"));
    }
}
