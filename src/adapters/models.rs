use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub thinking_tokens: u64,
    pub cache_read_tokens: u64,
}

pub fn format_number(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut res = String::with_capacity(len + (len / 3));
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            res.push(',');
        }
        res.push(b as char);
    }
    res
}

pub fn parse_token_usage(val: &Value) -> TokenUsage {
    let input = val
        .get("input_tokens")
        .or_else(|| val.get("last_input_tokens"))
        .or_else(|| val.get("prompt_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let output = val
        .get("output_tokens")
        .or_else(|| val.get("last_output_tokens"))
        .or_else(|| val.get("completion_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let total = val
        .get("total_tokens")
        .or_else(|| val.get("last_total_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(input + output);
    let thinking = val
        .get("thinking_tokens")
        .or_else(|| val.get("reasoning_output_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let cache = val
        .get("cache_read_tokens")
        .or_else(|| val.get("cached_input_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: total,
        thinking_tokens: thinking,
        cache_read_tokens: cache,
    }
}

impl TokenUsage {
    pub fn format_summary(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!("입력: {}", format_number(self.input_tokens)));
        parts.push(format!("출력: {}", format_number(self.output_tokens)));
        if self.thinking_tokens > 0 {
            parts.push(format!("추론: {}", format_number(self.thinking_tokens)));
        }
        if self.cache_read_tokens > 0 {
            parts.push(format!(
                "캐시 절감: {}",
                format_number(self.cache_read_tokens)
            ));
        }
        format!(
            "-# ⚡ **[실시간 사용량]** 이번 턴 소비: **{}** 토큰 ({})",
            format_number(self.total_tokens),
            parts.join(" | ")
        )
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEventType {
    Chunk,
    SessionId,
    Thinking,
    ToolUse,
    ToolResult,
    Usage,
    Done,
    Error,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AgentEvent {
    pub event_type: AgentEventType,
    pub content: String,
    pub agent: String,
    pub usage: Option<TokenUsage>,
}

impl AgentEvent {
    pub fn new(
        event_type: AgentEventType,
        content: impl Into<String>,
        agent: impl Into<String>,
    ) -> Self {
        Self {
            event_type,
            content: content.into(),
            agent: agent.into(),
            usage: None,
        }
    }

    pub fn usage(usage: TokenUsage, agent: impl Into<String>) -> Self {
        Self {
            event_type: AgentEventType::Usage,
            content: String::new(),
            agent: agent.into(),
            usage: Some(usage),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionContext {
    pub session_id: Option<String>,
    pub working_dir: String,
    pub caller_name: String,
    #[serde(default)]
    pub model_override: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_format_number() {
        assert_eq!(format_number(0), "0");
        assert_eq!(format_number(5), "5");
        assert_eq!(format_number(999), "999");
        assert_eq!(format_number(1000), "1,000");
        assert_eq!(format_number(12345), "12,345");
        assert_eq!(format_number(1234567), "1,234,567");
    }

    #[test]
    fn test_parse_token_usage_antigravity() {
        let val = json!({
            "input_tokens": 1250,
            "output_tokens": 340,
            "total_tokens": 1590,
            "thinking_tokens": 512,
            "cache_read_tokens": 100
        });
        let usage = parse_token_usage(&val);
        assert_eq!(usage.input_tokens, 1250);
        assert_eq!(usage.output_tokens, 340);
        assert_eq!(usage.total_tokens, 1590);
        assert_eq!(usage.thinking_tokens, 512);
        assert_eq!(usage.cache_read_tokens, 100);

        let summary = usage.format_summary();
        assert!(summary.contains("이번 턴 소비: **1,590** 토큰"));
        assert!(summary.contains("입력: 1,250"));
        assert!(summary.contains("출력: 340"));
        assert!(summary.contains("추론: 512"));
        assert!(summary.contains("캐시 절감: 100"));
    }

    #[test]
    fn test_parse_token_usage_codex() {
        let val = json!({
            "last_input_tokens": 800,
            "last_output_tokens": 200,
            "last_total_tokens": 1000,
            "reasoning_output_tokens": 256,
            "cached_input_tokens": 50
        });
        let usage = parse_token_usage(&val);
        assert_eq!(usage.input_tokens, 800);
        assert_eq!(usage.output_tokens, 200);
        assert_eq!(usage.total_tokens, 1000);
        assert_eq!(usage.thinking_tokens, 256);
        assert_eq!(usage.cache_read_tokens, 50);
    }
}
