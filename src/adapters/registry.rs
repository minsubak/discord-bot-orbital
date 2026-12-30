use crate::bot::webhook::AgentPersona;

/// 지원 및 확장 예정 AI 에이전트 식별자입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentId {
    Antigravity,
    Codex,
    OpenCode,
    Claude,
}

/// 단일 에이전트의 라우팅·표시 메타데이터입니다.
#[derive(Debug, Clone, Copy)]
pub struct AgentSpec {
    pub id: AgentId,
    pub key: &'static str,
    pub display_name: &'static str,
    pub emoji: &'static str,
    pub callsigns: &'static [&'static str],
    pub implemented: bool,
}

/// 중앙 에이전트 레지스트리 (신규 CLI 연동 시 여기와 어댑터 1개만 추가하면 전 경로 연동)
pub const AGENTS: &[AgentSpec] = &[
    AgentSpec {
        id: AgentId::Antigravity,
        key: "antigravity",
        display_name: "🪐 Antigravity",
        emoji: "🪐",
        callsigns: &["agy", "gem", "gemini", "antigravity", "제미나이"],
        implemented: true,
    },
    AgentSpec {
        id: AgentId::Codex,
        key: "codex",
        display_name: "⚡ Codex",
        emoji: "⚡",
        callsigns: &["cdx", "codex", "gpt", "코덱스"],
        implemented: true,
    },
    AgentSpec {
        id: AgentId::OpenCode,
        key: "opencode",
        display_name: "🌊 OpenCode",
        emoji: "🌊",
        callsigns: &["oc", "zen", "opencode", "오픈코드"],
        implemented: true,
    },
    AgentSpec {
        id: AgentId::Claude,
        key: "claude",
        display_name: "🟠 Claude",
        emoji: "🟠",
        callsigns: &["cc", "cld", "claude", "클로드"],
        implemented: false,
    },
];

impl AgentId {
    pub fn spec(&self) -> &'static AgentSpec {
        AGENTS
            .iter()
            .find(|s| s.id == *self)
            .unwrap_or(&AGENTS[0])
    }

    pub fn key(&self) -> &'static str {
        self.spec().key
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let norm = key.trim().to_lowercase();
        AGENTS.iter().find(|s| s.key == norm).map(|s| s.id)
    }

    pub fn to_persona(&self) -> AgentPersona {
        match self {
            Self::Antigravity => AgentPersona::Antigravity,
            Self::Codex => AgentPersona::Codex,
            Self::OpenCode => AgentPersona::OpenCode,
            Self::Claude => AgentPersona::Claude,
        }
    }

    #[allow(dead_code)]
    pub fn speaker_badge(&self) -> String {
        let spec = self.spec();
        let plain_name = spec
            .display_name
            .strip_prefix(spec.emoji)
            .map(|s| s.trim())
            .unwrap_or(spec.display_name);
        format!("-# {} **{}**", spec.emoji, plain_name)
    }
}

/// 현재 연동 완료된 에이전트 표시 이름 목록을 쉼표로 결합해 반환합니다.
pub fn implemented_agents_display() -> String {
    AGENTS
        .iter()
        .filter(|s| s.implemented)
        .map(|s| s.display_name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// 문장 첫머리 콜사인 파싱 결과입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallsignDirective {
    pub agent: AgentId,
    /// `cdx!`처럼 `!`가 붙은 경우 채널의 기본 Sticky 에이전트를 즉시 전환
    pub make_sticky: bool,
    pub remaining_prompt: String,
}

fn match_leading_callsign(text: &str) -> Option<(AgentId, &str)> {
    let trimmed = text.trim_start();
    let without_at = trimmed.strip_prefix('@').unwrap_or(trimmed);

    // 콜사인 길이 내림차순 매칭으로 부분 접두사 충돌 방지
    let mut best: Option<(AgentId, usize)> = None;
    for spec in AGENTS {
        for &cs in spec.callsigns {
            if let Some(prefix) = without_at.get(..cs.len()) {
                if prefix.eq_ignore_ascii_case(cs) {
                    if best.map(|(_, l)| cs.len() > l).unwrap_or(true) {
                        best = Some((spec.id, cs.len()));
                    }
                }
            }
        }
    }

    let (agent, len) = best?;
    Some((agent, &without_at[len..]))
}

/// 문장 첫머리 단축 콜사인(`agy`, `cdx`, `cdx!`, `코덱스:`, `@gpt` 등)을 파싱합니다.
/// 문장 중간에 포함된 단어는 절대 매칭하지 않습니다.
pub fn parse_callsign_directive(raw: &str) -> Option<CallsignDirective> {
    let (agent, mut rest) = match_leading_callsign(raw)?;

    let mut make_sticky = false;
    if let Some(after_bang) = rest.strip_prefix('!') {
        make_sticky = true;
        rest = after_bang;
    } else if let Some(after_voc) = rest.strip_prefix("야").or_else(|| rest.strip_prefix("아")) {
        rest = after_voc;
    }

    // 콜사인 직후가 유효한 구분자(공백, :, ,, 줄바꿈 또는 sticky 단독 입력 시 끝)여야 함
    if rest.is_empty() {
        return if make_sticky {
            Some(CallsignDirective {
                agent,
                make_sticky: true,
                remaining_prompt: String::new(),
            })
        } else {
            None
        };
    }

    let first_ch = rest.chars().next()?;
    if !(first_ch.is_whitespace() || matches!(first_ch, ':' | ',' | '：')) {
        return None;
    }

    let remaining = rest
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | ',' | '：'))
        .trim()
        .to_string();

    if !make_sticky && remaining.is_empty() {
        return None;
    }

    Some(CallsignDirective {
        agent,
        make_sticky,
        remaining_prompt: remaining,
    })
}

/// 이모지 리액션 문자를 에이전트 식별자로 매핑합니다.
pub fn agent_from_emoji(emoji: &str) -> Option<AgentId> {
    match emoji {
        "🪐" | "🌌" => Some(AgentId::Antigravity),
        "⚡" | "🤖" => Some(AgentId::Codex),
        "🌊" => Some(AgentId::OpenCode),
        "🟠" => Some(AgentId::Claude),
        _ => None,
    }
}

/// Discord 답장 대상 봇 메시지의 웹훅 작성자명 또는 본문 첫 줄 발화자 배지에서 에이전트를 식별합니다.
pub fn detect_agent_from_message(author_name: &str, content: &str) -> Option<AgentId> {
    let author_lower = author_name.to_lowercase();
    for spec in AGENTS {
        if author_lower.contains(spec.key) || author_lower.contains(spec.emoji) {
            return Some(spec.id);
        }
    }

    let first_line = content.lines().next().unwrap_or("").trim();
    if first_line.starts_with("-# ") {
        let lower = first_line.to_lowercase();
        for spec in AGENTS {
            if first_line.contains(spec.emoji) || lower.contains(spec.key) {
                return Some(spec.id);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_callsign_single_turn_codex_and_agy() {
        let d1 = parse_callsign_directive("cdx 이 함수 단위 테스트 작성해줘").unwrap();
        assert_eq!(d1.agent, AgentId::Codex);
        assert!(!d1.make_sticky);
        assert_eq!(d1.remaining_prompt, "이 함수 단위 테스트 작성해줘");

        let d2 = parse_callsign_directive("코덱스: 코드 리뷰 부탁해").unwrap();
        assert_eq!(d2.agent, AgentId::Codex);
        assert!(!d2.make_sticky);
        assert_eq!(d2.remaining_prompt, "코드 리뷰 부탁해");

        let d3 = parse_callsign_directive("@AGY 아키텍처 점검해줘").unwrap();
        assert_eq!(d3.agent, AgentId::Antigravity);
        assert!(!d3.make_sticky);
        assert_eq!(d3.remaining_prompt, "아키텍처 점검해줘");

        let d4 = parse_callsign_directive("제미나이, 요약해줘").unwrap();
        assert_eq!(d4.agent, AgentId::Antigravity);
        assert_eq!(d4.remaining_prompt, "요약해줘");
    }

    #[test]
    fn test_parse_callsign_sticky_switch() {
        let d1 = parse_callsign_directive("cdx!").unwrap();
        assert_eq!(d1.agent, AgentId::Codex);
        assert!(d1.make_sticky);
        assert!(d1.remaining_prompt.is_empty());

        let d2 = parse_callsign_directive("agy! 설계부터 다시 보자").unwrap();
        assert_eq!(d2.agent, AgentId::Antigravity);
        assert!(d2.make_sticky);
        assert_eq!(d2.remaining_prompt, "설계부터 다시 보자");
    }

    #[test]
    fn test_parse_callsign_ignores_mid_sentence_mentions() {
        assert!(parse_callsign_directive("방금 codex 연동 끝냈어").is_none());
        assert!(parse_callsign_directive("gemini랑 비교해서 어때?").is_none());
        assert!(parse_callsign_directive("codex-cli 설치 완료").is_none());
        assert!(parse_callsign_directive("cdx").is_none());
    }

    #[test]
    fn test_detect_agent_from_badge_and_author() {
        assert_eq!(
            detect_agent_from_message("⚡ Codex", "본문입니다"),
            Some(AgentId::Codex)
        );
        assert_eq!(
            detect_agent_from_message("orbital", "-# ⚡ **Codex**\n테스트 완료"),
            Some(AgentId::Codex)
        );
        assert_eq!(
            detect_agent_from_message("orbital", "-# 🪐 **Antigravity**\n설계 완료"),
            Some(AgentId::Antigravity)
        );
        assert_eq!(detect_agent_from_message("orbital", "일반 안내 메시지"), None);
    }

    #[test]
    fn test_agent_from_emoji_and_unimplemented_slots() {
        assert_eq!(agent_from_emoji("🪐"), Some(AgentId::Antigravity));
        assert_eq!(agent_from_emoji("⚡"), Some(AgentId::Codex));
        let oc = agent_from_emoji("🌊").unwrap();
        assert_eq!(oc, AgentId::OpenCode);
        assert!(oc.spec().implemented);
        let cc = agent_from_emoji("🟠").unwrap();
        assert_eq!(cc, AgentId::Claude);
        assert!(!cc.spec().implemented);
        assert!(implemented_agents_display().contains("OpenCode"));
        assert!(!implemented_agents_display().contains("Claude"));
    }
}
