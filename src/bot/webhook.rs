use anyhow::{Context, Result};
use poise::serenity_prelude as serenity;
use regex::Regex;
use reqwest::multipart::{Form, Part};
use serde_json::json;
use std::sync::LazyLock;
use std::time::Duration;
use tracing::{error, warn};

static LINK_LABEL_BACKTICK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[`([^`\n]+)`\]\(").expect("valid link backtick regex"));
static TRIPLE_BACKTICK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"`{3,}").expect("valid triple backtick regex"));

/// CommonMark 펜스 라인(` ```lang ` 또는 ` ````markdown `)을 파싱해 `(연속 백틱 수, info 문자열)`을 반환합니다.
/// CommonMark 4.5 규칙에 따라 info 문자열에 백틱이 포함된 경우(예: 줄 시작 인라인 코드)는 펜스로 간주하지 않습니다.
pub(crate) fn parse_fence_line(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_start();
    let count = trimmed.bytes().take_while(|&b| b == b'`').count();
    if count >= 3 {
        let info = trimmed[count..].trim();
        if info.contains('`') {
            return None;
        }
        Some((count, info))
    } else {
        None
    }
}

/// 펜스 언어 태그가 마크다운(`md` / `markdown`)인지 판별합니다.
pub(crate) fn is_markdown_fence_lang(info: &str) -> bool {
    matches!(
        info.split_whitespace()
            .next()
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "md" | "markdown"
    )
}

/// 줄 단위 펜스 상태 전이 결과입니다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FenceTransition<'a> {
    Outside,
    Opened { info: &'a str },
    NestedFence { info: &'a str },
    Inside,
    Closed,
}

/// CommonMark 펜스 길이 및 `markdown`/`md` 내부 동일 길이 중첩 깊이를 추적하는 공통 상태 머신입니다.
#[derive(Debug, Default)]
pub(crate) struct FenceTracker {
    open_fence_len: Option<usize>,
    is_markdown_outer: bool,
    nested_inner_depth: usize,
}

impl FenceTracker {
    pub(crate) fn is_open(&self) -> bool {
        self.open_fence_len.is_some()
    }

    pub(crate) fn feed<'a>(&mut self, line: &'a str) -> FenceTransition<'a> {
        if let Some(open_len) = self.open_fence_len {
            if let Some((count, info)) = parse_fence_line(line) {
                if count >= open_len && info.is_empty() {
                    if self.nested_inner_depth > 0 {
                        self.nested_inner_depth -= 1;
                        return FenceTransition::NestedFence { info };
                    }
                    self.open_fence_len = None;
                    self.is_markdown_outer = false;
                    self.nested_inner_depth = 0;
                    return FenceTransition::Closed;
                }
                if self.is_markdown_outer && count >= open_len && !info.is_empty() {
                    self.nested_inner_depth += 1;
                }
                return FenceTransition::NestedFence { info };
            }
            return FenceTransition::Inside;
        }

        if let Some((count, info)) = parse_fence_line(line) {
            self.open_fence_len = Some(count);
            self.is_markdown_outer = is_markdown_fence_lang(info);
            self.nested_inner_depth = 0;
            return FenceTransition::Opened { info };
        }

        FenceTransition::Outside
    }
}

/// 줄 중간(펜스 외부 또는 내부 텍스트)에 포함된 3연속 이상 백틱을 제로폭 공백으로 무력화해
/// Discord 클라이언트가 의도치 않게 코드블록을 열거나 조기 종료하지 않도록 합니다.
fn neutralize_inline_triple_backticks(line: &str) -> String {
    TRIPLE_BACKTICK_RE
        .replace_all(line, |caps: &regex::Captures<'_>| {
            let s = &caps[0];
            format!("`\u{200B}{}", &s[1..])
        })
        .into_owned()
}

/// Discord 클라이언트가 지원하지 않는 중첩 백틱 코드펜스(` ```` ` 또는 ` ```markdown ` 내부의 ` ``` `),
/// 링크 라벨 내부 백틱, 문장 중간 평문 ` ``` `를 안전한 형태로 정규화합니다.
pub fn sanitize_discord_markdown(content: &str) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    let mut tracker = FenceTracker::default();

    for line in content.lines() {
        let leading_ws_len = line.len() - line.trim_start().len();
        let leading_ws = &line[..leading_ws_len];

        match tracker.feed(line) {
            FenceTransition::Opened { info } => {
                // 바깥 코드블록 시작 (4개 이상 백틱도 3-백틱으로 정규화)
                out_lines.push(format!("{}```{}", leading_ws, info));
            }
            FenceTransition::NestedFence { info } => {
                // 중첩된 내부 펜스(예: ```text, ```python, ```) → 물결 펜스로 치환해 조기 종료 방지
                out_lines.push(format!("{}~~~{}", leading_ws, info));
            }
            FenceTransition::Closed => {
                // 바깥 코드블록 정상 종료 (Discord 호환 3-백틱으로 정규화)
                out_lines.push(format!("{}```", leading_ws));
            }
            FenceTransition::Inside => {
                out_lines.push(neutralize_inline_triple_backticks(line));
            }
            FenceTransition::Outside => {
                let cleaned_link = LINK_LABEL_BACKTICK_RE.replace_all(line, "[$1](");
                out_lines.push(neutralize_inline_triple_backticks(&cleaned_link));
            }
        }
    }

    if tracker.is_open() {
        out_lines.push("```".to_string());
    }

    out_lines.join("\n")
}

/// 코드블록 밖의 굵은 글씨(`**`) 개수가 홀수인지 판별합니다.
fn has_unbalanced_bold_outside_code(chunk: &str) -> bool {
    let mut in_fence = false;
    let mut bold_count = 0usize;
    for line in chunk.lines() {
        if let Some((count, info)) = parse_fence_line(line) {
            if count >= 3 {
                if in_fence && info.is_empty() {
                    in_fence = false;
                } else if !in_fence {
                    in_fence = true;
                }
                continue;
            }
        }
        if !in_fence {
            bold_count += line.matches("**").count();
        }
    }
    bold_count % 2 != 0
}

/// Discord 단일 메시지 2,000자 제한에 안전 여유를 둔 기본 청크 문자 수 한도
pub const DISCORD_SAFE_CHUNK_CHARS: usize = 1900;

pub struct WebhookDelivery {
    http: reqwest::Client,
    webhook_url: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum AgentPersona {
    Antigravity,
    Codex,
    OpenCode,
    Claude,
    OrbitalCore,
}

impl AgentPersona {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Antigravity => "🪐 Antigravity",
            Self::Codex => "⚡ Codex",
            Self::OpenCode => "🌊 OpenCode",
            Self::Claude => "🟠 Claude",
            Self::OrbitalCore => "🛰️ Orbital Core",
        }
    }

    pub fn avatar_url(&self) -> &'static str {
        match self {
            Self::Antigravity => {
                "https://cdn.discordapp.com/emojis/1218585973957296218.webp?size=96&quality=lossless"
            }
            Self::Codex => {
                "https://cdn.discordapp.com/emojis/1218585971436515328.webp?size=96&quality=lossless"
            }
            Self::OpenCode | Self::Claude | Self::OrbitalCore => {
                "https://cdn.discordapp.com/emojis/1218585968940879942.webp?size=96&quality=lossless"
            }
        }
    }

    /// 웹훅 미사용(단일 봇) 환경에서 응답 상단에 붙일 발화자 배지입니다.
    pub fn speaker_badge(&self) -> Option<&'static str> {
        match self {
            Self::Antigravity => Some("-# 🪐 **Antigravity**"),
            Self::Codex => Some("-# ⚡ **Codex**"),
            Self::OpenCode => Some("-# 🌊 **OpenCode**"),
            Self::Claude => Some("-# 🟠 **Claude**"),
            Self::OrbitalCore => None,
        }
    }
}

/// 본문 첫 줄에 발화자 배지가 없는 경우 중복 없이 부착합니다.
pub fn prepend_speaker_badge(persona: AgentPersona, content: &str) -> String {
    let Some(badge) = persona.speaker_badge() else {
        return content.to_string();
    };
    let trimmed = content.trim_start();
    if trimmed.starts_with("-# 🪐")
        || trimmed.starts_with("-# ⚡")
        || trimmed.starts_with("-# 🌊")
        || trimmed.starts_with("-# 🟠")
    {
        return content.to_string();
    }
    format!("{}\n{}", badge, content)
}

#[allow(dead_code)]
impl WebhookDelivery {
    pub fn new(webhook_url: Option<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            webhook_url,
        }
    }

    /// 디스코드 채널로 페르소나가 적용된 메시지 전송 (UTF-8 안전 분할 + 코드블록 유지)
    pub async fn send_persona_message(
        &self,
        persona: AgentPersona,
        content: &str,
        channel_webhook_url: Option<&str>,
    ) -> Result<()> {
        let url = channel_webhook_url
            .or(self.webhook_url.as_deref())
            .context("사용 가능한 디스코드 Webhook URL이 설정되지 않았습니다.")?;

        let chunks = split_discord_message(content, DISCORD_SAFE_CHUNK_CHARS);
        let total = chunks.len();

        for (idx, chunk) in chunks.into_iter().enumerate() {
            let payload = json!({
                "username": persona.display_name(),
                "avatar_url": persona.avatar_url(),
                "content": chunk,
            });

            let res = self.http.post(url).json(&payload).send().await?;

            if !res.status().is_success() {
                let status = res.status();
                let text = res.text().await.unwrap_or_default();
                error!("⚠️ [Webhook 전송 실패] 상태: {}, 응답: {}", status, text);
            }

            if idx + 1 < total {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        }

        Ok(())
    }

    /// 웹훅이 설정되어 있으면 페르소나 메시지로 전송하고, 미설정/실패 시 일반 채널에 무손실 분할 폴백합니다.
    pub async fn send_persona_or_channel(
        &self,
        http: &serenity::Http,
        channel_id: serenity::ChannelId,
        persona: AgentPersona,
        content: &str,
        channel_webhook_url: Option<&str>,
    ) {
        if content.trim().is_empty() {
            return;
        }
        if self
            .send_persona_message(persona, content, channel_webhook_url)
            .await
            .is_err()
        {
            let badged = prepend_speaker_badge(persona, content);
            send_channel_chunks(http, channel_id, &badged).await;
        }
    }

    /// 코드 블록 산출물 파일 첨부 전송 (메모리 버퍼 ➔ multipart)
    pub async fn send_deliverable_attachment(
        &self,
        persona: AgentPersona,
        filename: &str,
        file_bytes: Vec<u8>,
        comment: &str,
        channel_webhook_url: Option<&str>,
    ) -> Result<()> {
        let url = channel_webhook_url
            .or(self.webhook_url.as_deref())
            .context("Webhook URL이 설정되지 않았습니다.")?;

        let part = Part::bytes(file_bytes)
            .file_name(filename.to_string())
            .mime_str("application/octet-stream")?;

        let payload_json = json!({
            "username": persona.display_name(),
            "avatar_url": persona.avatar_url(),
            "content": comment,
        })
        .to_string();

        let form = Form::new()
            .text("payload_json", payload_json)
            .part("files[0]", part);

        let res = self.http.post(url).multipart(form).send().await?;

        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            error!(
                "⚠️ [Webhook 파일 첨부 실패] 상태: {}, 응답: {}",
                status, text
            );
        }

        Ok(())
    }
}

/// 일반 Discord 채널(또는 스레드)에 2,000자 제한을 지켜 무손실 분할 전송합니다.
pub async fn send_channel_chunks(
    http: &serenity::Http,
    channel_id: serenity::ChannelId,
    content: &str,
) {
    send_channel_chunks_internal(http, channel_id, content, false).await;
}

/// 스레드 상세 작업 로그용: 푸시·배지 알림 없이(SUPPRESS_NOTIFICATIONS) 무손실 분할 전송합니다.
pub async fn send_silent_channel_chunks(
    http: &serenity::Http,
    channel_id: serenity::ChannelId,
    content: &str,
) {
    send_channel_chunks_internal(http, channel_id, content, true).await;
}

async fn send_channel_chunks_internal(
    http: &serenity::Http,
    channel_id: serenity::ChannelId,
    content: &str,
    silent: bool,
) {
    if content.trim().is_empty() {
        return;
    }

    let chunks = split_discord_message(content, DISCORD_SAFE_CHUNK_CHARS);
    let total = chunks.len();

    for (idx, chunk) in chunks.into_iter().enumerate() {
        let mut msg = serenity::CreateMessage::new().content(&chunk);
        if silent {
            msg = msg.flags(serenity::MessageFlags::SUPPRESS_NOTIFICATIONS);
        }
        if let Err(e) = channel_id.send_message(http, msg).await {
            warn!(
                "⚠️ [Discord 메시지 전송 실패] 채널 {}, 청크 {}/{}: {}",
                channel_id.get(),
                idx + 1,
                total,
                e
            );
        }
        if idx + 1 < total {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// 단일 긴 줄을 UTF-8 문자 경계에서 안전하게 분할합니다.
/// 가능하면 마지막 20% 이내 공백에서 끊어 가독성을 보존합니다.
fn split_long_line(line: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 {
        return vec![line.to_string()];
    }
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= max_chars {
        return vec![line.to_string()];
    }

    let mut out = Vec::new();
    let mut start = 0;

    while start < chars.len() {
        let remaining = chars.len() - start;
        if remaining <= max_chars {
            out.push(chars[start..].iter().collect());
            break;
        }

        let hard_end = start + max_chars;
        let search_floor = start + (max_chars * 4 / 5);
        let mut split_at = hard_end;
        for i in (search_floor..hard_end).rev() {
            if chars[i].is_whitespace() {
                split_at = i;
                break;
            }
        }

        if split_at == start {
            split_at = hard_end;
        }

        let piece: String = chars[start..split_at].iter().collect();
        out.push(piece);
        start = split_at;
        while start < chars.len() && chars[start] == ' ' {
            start += 1;
        }
    }

    out
}

/// 줄/코드펜스 인식 분할기: 단일 논리 블록이 max_chars를 초과할 때만 호출됩니다.
/// 코드블록(```lang) 중간에서 분할되는 경우 청크 끝에서 닫고 다음 청크 시작에서 다시 열어 마크다운을 유지합니다.
fn split_oversized_block(content: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(16);
    if char_len(content) <= limit {
        return vec![content.to_string()];
    }

    let mut result: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let mut open_fence: Option<String> = None;

    let flush = |chunks: &mut Vec<String>,
                 buf: &mut String,
                 buf_chars: &mut usize,
                 fence: &Option<String>| {
        if buf.is_empty() {
            return;
        }
        if fence.is_some() {
            buf.push_str("\n```");
        }
        chunks.push(std::mem::take(buf));
        *buf_chars = 0;
        if let Some(ref lang) = fence {
            let header = format!("```{}\n", lang);
            *buf_chars = char_len(&header);
            buf.push_str(&header);
        }
    };

    for line in content.lines() {
        let trimmed = line.trim_start();
        let is_fence_line = trimmed.starts_with("```");

        let close_reserve = if open_fence.is_some() && !is_fence_line {
            4 // "\n```"
        } else {
            0
        };
        let sep = if current.is_empty() || current.ends_with('\n') {
            0
        } else {
            1
        };
        let line_chars = char_len(line);

        if current_chars + sep + line_chars + close_reserve > limit && current_chars > 0 {
            flush(&mut result, &mut current, &mut current_chars, &open_fence);
        }

        // 단일 줄 자체가 limit을 넘는 경우 문자 경계 기준으로 안전 분할
        let open_overhead = open_fence.as_ref().map(|l| char_len(l) + 4).unwrap_or(0);
        let available_for_line = limit.saturating_sub(open_overhead + 4).max(8);

        if line_chars > available_for_line {
            if !current.is_empty() && !current.ends_with('\n') {
                flush(&mut result, &mut current, &mut current_chars, &open_fence);
            }
            let pieces = split_long_line(line, available_for_line);
            for (i, piece) in pieces.into_iter().enumerate() {
                if i > 0 {
                    flush(&mut result, &mut current, &mut current_chars, &open_fence);
                }
                let p_chars = char_len(&piece);
                let p_sep = if current.is_empty() || current.ends_with('\n') {
                    0
                } else {
                    1
                };
                if p_sep == 1 {
                    current.push('\n');
                    current_chars += 1;
                }
                current.push_str(&piece);
                current_chars += p_chars;
            }
        } else {
            if !current.is_empty() && !current.ends_with('\n') {
                current.push('\n');
                current_chars += 1;
            }
            current.push_str(line);
            current_chars += line_chars;
        }

        if is_fence_line {
            if open_fence.is_some() {
                open_fence = None;
            } else {
                let lang = trimmed.trim_start_matches('`').trim().to_string();
                open_fence = Some(lang);
            }
        }
    }

    if !current.is_empty() {
        result.push(current);
    }

    result
}

fn is_header_or_lead_in(block: &str) -> bool {
    let trimmed = block.trim();
    if trimmed.is_empty() || char_len(trimmed) > 160 {
        return false;
    }
    let line_count = trimmed.lines().count();
    if line_count > 2 {
        return false;
    }
    let first_line = trimmed.lines().next().unwrap_or("").trim();
    let last_line = trimmed.lines().last().unwrap_or("").trim();
    first_line.starts_with('#')
        || last_line.ends_with(':')
        || last_line.ends_with(":**")
}

fn is_list_or_code_block(block: &str) -> bool {
    let trimmed = block.trim_start();
    trimmed.starts_with("```")
        || trimmed.starts_with("• ")
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
}

/// 원문을 코드블록/문단/구분선 단위의 논리 블록으로 분리하고,
/// 짧은 제목/안내 문구와 바로 뒤 코드블록·목록을 묶어 고아 헤더를 방지합니다.
fn parse_logical_blocks(content: &str) -> Vec<String> {
    let mut raw_blocks: Vec<String> = Vec::new();
    let mut buf: Vec<&str> = Vec::new();
    let mut open_fence_len: Option<usize> = None;

    for line in content.lines() {
        let trimmed = line.trim_start();

        if let Some(open_len) = open_fence_len {
            buf.push(line);
            if let Some((count, info)) = parse_fence_line(line) {
                if count >= open_len && info.is_empty() {
                    raw_blocks.push(buf.join("\n"));
                    buf.clear();
                    open_fence_len = None;
                }
            }
            continue;
        }

        if let Some((count, _info)) = parse_fence_line(line) {
            if !buf.is_empty() {
                raw_blocks.push(buf.join("\n"));
                buf.clear();
            }
            buf.push(line);
            open_fence_len = Some(count);
            continue;
        }

        let is_divider = trimmed.starts_with("━━━");
        if trimmed.is_empty() {
            if !buf.is_empty() {
                raw_blocks.push(buf.join("\n"));
                buf.clear();
            }
        } else if is_divider {
            if !buf.is_empty() {
                raw_blocks.push(buf.join("\n"));
                buf.clear();
            }
            raw_blocks.push(line.to_string());
        } else {
            buf.push(line);
        }
    }

    if !buf.is_empty() {
        raw_blocks.push(buf.join("\n"));
    }

    // 짧은 제목/라벨 블록과 직후 코드블록/목록 블록 결합
    let mut merged: Vec<String> = Vec::new();
    let mut iter = raw_blocks.into_iter().peekable();
    while let Some(block) = iter.next() {
        if is_header_or_lead_in(&block) {
            if let Some(next) = iter.peek() {
                if is_list_or_code_block(next) && !next.trim_start().starts_with("━━━") {
                    let next_block = iter.next().unwrap_or_default();
                    let sep = if next_block.trim_start().starts_with("```") {
                        "\n"
                    } else {
                        "\n\n"
                    };
                    merged.push(format!("{}{}{}", block, sep, next_block));
                    continue;
                }
            }
        }
        merged.push(block);
    }

    merged
}

/// UTF-8 문자 수 및 문단·코드블록 논리 경계 기준으로 Discord 메시지를 자연스럽게 분할합니다.
/// 단일 블록이 한도를 초과하면 줄/코드펜스 인식 분할기로 내려가 마크다운을 보존합니다.
pub fn split_discord_message(content: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(16);
    let normalized = sanitize_discord_markdown(content);
    if char_len(&normalized) <= limit {
        return vec![normalized];
    }

    let blocks = parse_logical_blocks(&normalized);
    if blocks.is_empty() {
        return vec![normalized];
    }

    let mut result: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;

    for block in blocks {
        let block_chars = char_len(&block);
        let sep = if current.is_empty() { "" } else { "\n\n" };
        let sep_chars = if current.is_empty() { 0 } else { 2 };

        if current_chars + sep_chars + block_chars <= limit {
            current.push_str(sep);
            current.push_str(&block);
            current_chars += sep_chars + block_chars;
            continue;
        }

        if !current.is_empty() {
            result.push(std::mem::take(&mut current));
            current_chars = 0;
        }

        if block_chars <= limit {
            current = block;
            current_chars = block_chars;
        } else {
            let sub_chunks = split_oversized_block(&block, limit);
            for sub in sub_chunks {
                if !sub.is_empty() {
                    result.push(sub);
                }
            }
        }
    }

    if !current.is_empty() {
        result.push(current);
    }

    // 분할 경계에서 코드블록 외부의 ** 굵은 글씨가 홀수 개로 끊긴 경우 앞뒤 균형 보정
    let mut carry_bold = false;
    for idx in 0..result.len() {
        if carry_bold {
            result[idx].insert_str(0, "**");
            carry_bold = false;
        }
        if idx + 1 < result.len() && has_unbalanced_bold_outside_code(&result[idx]) {
            result[idx].push_str("**");
            carry_bold = true;
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_short_message_single_chunk() {
        let msg = "짧은 한글 응답입니다.";
        let chunks = split_discord_message(msg, 1900);
        assert_eq!(chunks, vec![msg]);
    }

    #[test]
    fn test_split_long_korean_message_preserves_all_text_and_respects_limit() {
        let mut lines = Vec::new();
        for i in 1..=80 {
            lines.push(format!(
                "항목 {}: 한글 테스트 문장입니다. 길이가 2000자를 초과하도록 충분히 작성합니다.",
                i
            ));
        }
        let full = lines.join("\n");
        assert!(full.chars().count() > 2500);

        let chunks = split_discord_message(&full, 1900);
        assert!(chunks.len() >= 2);
        for chunk in &chunks {
            assert!(
                chunk.chars().count() <= 2000,
                "청크가 2000자를 초과했습니다: {}",
                chunk.chars().count()
            );
        }

        // 모든 항목이 손실 없이 포함되는지 확인
        let joined = chunks.join("\n");
        for i in 1..=80 {
            assert!(joined.contains(&format!("항목 {}:", i)));
        }
    }

    #[test]
    fn test_split_preserves_fenced_code_blocks_across_chunks() {
        let mut lines = vec!["```rust".to_string()];
        for i in 1..=40 {
            lines.push(format!("let line_{} = \"한글 코드블록 테스트 라인\";", i));
        }
        lines.push("```".to_string());
        let full = lines.join("\n");

        let chunks = split_discord_message(&full, 400);
        assert!(chunks.len() >= 3);

        for chunk in &chunks {
            assert!(chunk.chars().count() <= 400);
            // 모든 청크에서 코드펜스(```) 개수가 짝수여야 마크다운이 깨지지 않음
            let fence_count = chunk.lines().filter(|l| l.trim_start().starts_with("```")).count();
            assert_eq!(
                fence_count % 2,
                0,
                "코드펜스가 짝을 이루지 않습니다:\n{}",
                chunk
            );
        }
        assert!(chunks[1].starts_with("```rust\n"));
        assert!(chunks.iter().any(|c| c.contains("let line_40 =")));
    }

    #[test]
    fn test_split_single_huge_korean_line_without_utf8_panic() {
        let huge = "가나다라마바사아자차카타파하".repeat(250);
        let chunks = split_discord_message(&huge, 500);
        assert!(chunks.len() >= 7);
        for chunk in &chunks {
            assert!(chunk.chars().count() <= 500);
        }
        assert_eq!(chunks.concat(), huge);
    }

    #[test]
    fn test_split_prefers_paragraph_and_keeps_header_with_code_block() {
        let intro = "가".repeat(320);
        let msg = format!(
            "{}\n\n### 반영 명령어\n```bash\nsystemctl restart orbital\ngit push origin main\n```",
            intro
        );
        let chunks = split_discord_message(&msg, 360);
        assert_eq!(chunks.len(), 2);
        assert!(!chunks[0].contains("### 반영 명령어"));
        assert!(chunks[1].starts_with("### 반영 명령어\n```bash\n"));
        assert!(chunks[1].ends_with("```"));
    }

    #[test]
    fn test_prepend_speaker_badge_avoids_duplicate() {
        let once = prepend_speaker_badge(AgentPersona::Codex, "테스트 완료");
        assert!(once.starts_with("-# ⚡ **Codex**\n"));
        let twice = prepend_speaker_badge(AgentPersona::Codex, &once);
        assert_eq!(twice, once);
        let core = prepend_speaker_badge(AgentPersona::OrbitalCore, "시스템 안내");
        assert_eq!(core, "시스템 안내");
    }

    #[test]
    fn test_sanitize_nested_four_backtick_markdown_block() {
        let nested = "안내 문장입니다.\n\n````markdown\n# 이슈 리포트\n\n```text\nEOF 오류\n```\n\n```python\nx = 1\n```\n````\n";
        let sanitized = sanitize_discord_markdown(nested);

        assert!(!sanitized.contains("````"));
        assert!(sanitized.contains("```markdown"));
        assert!(sanitized.contains("~~~text"));
        assert!(sanitized.contains("~~~python"));

        // 분할 후에도 모든 청크의 3-백틱 펜스 개수가 짝수여야 함
        let chunks = split_discord_message(nested, 80);
        for chunk in &chunks {
            let fence_count = chunk
                .lines()
                .filter(|l| parse_fence_line(l).is_some())
                .count();
            assert_eq!(
                fence_count % 2,
                0,
                "청크의 백틱 펜스가 짝을 이루지 않습니다:\n{}",
                chunk
            );
        }
    }

    #[test]
    fn test_sanitize_midline_triple_backtick_and_link_backticks() {
        let raw = "본문 내 [`webhook.rs`](file:///workspace/webhook.rs) 와 평문 ``` 기호 주의";
        let sanitized = sanitize_discord_markdown(raw);
        assert!(sanitized.contains("[webhook.rs](file:///workspace/webhook.rs)"));
        assert!(!sanitized.contains("```"));
        assert!(sanitized.contains("`\u{200B}``"));
    }

    #[test]
    fn test_split_balances_bold_across_chunks() {
        let raw = format!("**앞부분 {}\n\n뒷부분**", "가".repeat(40));
        let chunks = split_discord_message(&raw, 35);
        assert!(chunks.len() >= 2);
        assert_eq!(chunks[0].matches("**").count() % 2, 0);
        assert!(chunks[1].starts_with("**"));
    }

    #[test]
    fn test_sanitize_nested_three_backtick_markdown_block() {
        let nested = "```markdown\n# 이슈 리포트\n\n```text\nEOF 오류\n```\n\n```python\nx = 1\n```\n\n## 조치 방안\n추가 설명 라인\n```\n";
        let sanitized = sanitize_discord_markdown(nested);

        assert!(sanitized.starts_with("```markdown\n"));
        assert!(sanitized.contains("~~~text\nEOF 오류\n~~~"));
        assert!(sanitized.contains("~~~python\nx = 1\n~~~"));
        assert!(sanitized.contains("## 조치 방안\n추가 설명 라인\n```"));

        let chunks = split_discord_message(nested, 80);
        for chunk in &chunks {
            let fence_count = chunk
                .lines()
                .filter(|l| parse_fence_line(l).is_some())
                .count();
            assert_eq!(
                fence_count % 2,
                0,
                "청크의 백틱 펜스가 짝을 이루지 않습니다:\n{}",
                chunk
            );
        }
        let joined = chunks.join("\n");
        assert!(joined.contains("## 조치 방안"));
        assert!(joined.contains("추가 설명 라인"));
    }

    #[test]
    fn test_parse_fence_line_rejects_inline_backticks_in_info() {
        assert_eq!(parse_fence_line("```foo```"), None);
        assert_eq!(parse_fence_line("   ```bar``` 설명"), None);
        let raw = "```foo``` 설명 문장입니다.\n다음 줄 일반 텍스트";
        let sanitized = sanitize_discord_markdown(raw);
        assert!(!sanitized.contains("```"));
        assert!(sanitized.contains("`\u{200B}``foo`\u{200B}``"));
        assert!(sanitized.ends_with("다음 줄 일반 텍스트"));
    }
}
