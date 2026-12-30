pub mod antigravity;
pub mod codex;
pub mod models;
pub mod opencode;
pub mod registry;

pub use antigravity::AntigravityAdapter;
pub use codex::CodexAdapter;
#[allow(unused_imports)]
pub use models::{
    format_number, parse_token_usage, AgentEvent, AgentEventType, ExecutionContext, TokenUsage,
};
pub use opencode::OpenCodeAdapter;
#[allow(unused_imports)]
pub use registry::{
    agent_from_emoji, detect_agent_from_message, implemented_agents_display,
    parse_callsign_directive, AgentId, AgentSpec, CallsignDirective,
};
