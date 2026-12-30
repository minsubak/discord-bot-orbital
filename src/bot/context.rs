use crate::orchestrator::SafetyGuard;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use poise::serenity_prelude as serenity;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tracing::{debug, info, warn};

const DEFAULT_UPLOAD_DIR: &str = "/tmp/orbital/uploads";
const DEFAULT_RETENTION_HOURS: u64 = 24;
const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024; // 25MB
const MAX_CURRENT_ATTACHMENTS: usize = 5;
const MAX_REFERENCED_ATTACHMENTS: usize = 3;
const MAX_HISTORY_ATTACHMENTS: usize = 3;
const HISTORY_FETCH_LIMIT: u8 = 10;
const MAX_HISTORY_CHARS: usize = 4000;
const MAX_SINGLE_MSG_CHARS: usize = 500;

/// 로컬에 다운로드된 Discord 첨부 파일 메타데이터입니다.
#[derive(Debug, Clone)]
pub struct SavedAttachment {
    pub source_label: String,
    pub filename: String,
    pub local_path: PathBuf,
    pub size_bytes: u64,
    pub is_image: bool,
}

/// 프롬프트 주입용 최근 채널 대화 히스토리 한 건입니다.
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub timestamp_kst: String,
    pub author: String,
    pub content: String,
    pub attachment_names: Vec<String>,
}

/// 히스토리와 첨부 파일 경로가 결합된 실행 컨텍스트 결과물입니다.
#[derive(Debug, Clone)]
pub struct EnrichedContext {
    pub prompt: String,
    pub saved_attachments: Vec<SavedAttachment>,
    #[allow(dead_code)]
    pub history_count: usize,
}

fn upload_dir() -> PathBuf {
    std::env::var("ORBITAL_UPLOAD_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_UPLOAD_DIR))
}

fn retention_hours() -> u64 {
    std::env::var("ORBITAL_UPLOAD_RETENTION_HOURS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_RETENTION_HOURS)
}

/// 경로 탐색 문자(`/`, `\`, `..`)를 제거하고 안전한 파일명만 남깁니다.
pub fn sanitize_filename(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .replace("..", "");

    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();

    let trimmed = cleaned.trim_matches(['.', '_']);
    if trimmed.is_empty() {
        "attachment.bin".to_string()
    } else if trimmed.chars().count() > 120 {
        trimmed.chars().take(120).collect()
    } else {
        trimmed.to_string()
    }
}

/// MIME 타입 또는 확장자 기준으로 이미지 첨부 파일 여부를 판별합니다.
pub fn is_image_attachment(filename: &str, content_type: Option<&str>) -> bool {
    if let Some(ct) = content_type {
        if ct.trim().to_lowercase().starts_with("image/") {
            return true;
        }
    }
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "heif"
    )
}

/// 파일 크기를 사람이 읽기 쉬운 단위(B / KB / MB)로 변환합니다.
pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut s: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// 히스토리와 첨부 파일 목록을 에이전트가 바로 이해할 수 있는 프롬프트로 조합합니다.
pub fn format_enriched_prompt(
    user_prompt: &str,
    history: &[HistoryEntry],
    attachments: &[SavedAttachment],
) -> String {
    if history.is_empty() && attachments.is_empty() {
        return user_prompt.to_string();
    }

    let mut sections: Vec<String> = Vec::new();

    if !history.is_empty() {
        let mut lines: Vec<String> = Vec::new();
        let mut used_chars = 0usize;

        for entry in history.iter().rev() {
            let mut body = truncate_chars(entry.content.trim(), MAX_SINGLE_MSG_CHARS);
            if !entry.attachment_names.is_empty() {
                let att_summary = format!("📎 [첨부: {}]", entry.attachment_names.join(", "));
                if body.is_empty() {
                    body = att_summary;
                } else {
                    body.push(' ');
                    body.push_str(&att_summary);
                }
            }
            if body.is_empty() {
                continue;
            }
            let line = format!("[{}] {}: {}", entry.timestamp_kst, entry.author, body);
            let line_len = line.chars().count() + 1;
            if used_chars + line_len > MAX_HISTORY_CHARS && !lines.is_empty() {
                break;
            }
            used_chars += line_len;
            lines.push(line);
        }

        if !lines.is_empty() {
            lines.reverse();
            sections.push(format!(
                "=== [Discord Channel Recent History] ===\n\
                 아래는 현재 채널의 최근 대화 기록입니다 (오래된 순). 직전 메시지의 링크·첨부·문맥을 참고하여 답변하세요.\n{}",
                lines.join("\n")
            ));
        }
    }

    if !attachments.is_empty() {
        let mut att_lines: Vec<String> = Vec::new();
        for att in attachments {
            let kind_label = if att.is_image { "이미지" } else { "파일" };
            att_lines.push(format!(
                "• [{} | {}] {} (로컬 경로: {}, 크기: {})",
                att.source_label,
                kind_label,
                att.filename,
                att.local_path.display(),
                format_file_size(att.size_bytes)
            ));
        }
        sections.push(format!(
            "=== [첨부 파일 목록] ===\n{}\n\
             💡 이미지/파일은 위 로컬 경로에서 read_file 등 멀티모달 도구로 직접 열람하여 확인하세요.",
            att_lines.join("\n")
        ));
    }

    sections.push(format!("=== [현재 사용자 요청] ===\n{}", user_prompt));
    sections.join("\n\n")
}

/// 보존 기한(retention_hours)을 지난 업로드 파일을 최선 삭제합니다.
pub fn cleanup_old_uploads(dir: &Path, hours: u64) {
    if hours == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let max_age = Duration::from_secs(hours.saturating_mul(3600));
    let now = SystemTime::now();

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if let Ok(elapsed) = now.duration_since(modified) {
            if elapsed > max_age {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

async fn download_attachment(
    att: &serenity::Attachment,
    source_label: &str,
    dir: &Path,
) -> Option<SavedAttachment> {
    if att.size as usize > MAX_ATTACHMENT_BYTES {
        warn!(
            "⚠️ [첨부 수신 스킵] 파일 크기 제한(25MB) 초과: {} ({})",
            att.filename,
            format_file_size(att.size as u64)
        );
        return None;
    }

    if let Err(e) = tokio::fs::create_dir_all(dir).await {
        warn!(
            "⚠️ [첨부 디렉토리 생성 실패] {}: {}",
            dir.display(),
            e
        );
        return None;
    }

    let safe_name = sanitize_filename(&att.filename);
    let local_path = dir.join(format!("{}_{}", att.id.get(), safe_name));
    let is_image = is_image_attachment(&att.filename, att.content_type.as_deref());

    // 동일 attachment ID가 이미 저장되어 있으면 재다운로드 없이 즉시 재사용
    if let Ok(meta) = tokio::fs::metadata(&local_path).await {
        if meta.is_file() && meta.len() > 0 {
            debug!("📎 [첨부 캐시 재사용] {}", local_path.display());
            return Some(SavedAttachment {
                source_label: source_label.to_string(),
                filename: att.filename.clone(),
                local_path,
                size_bytes: meta.len(),
                is_image,
            });
        }
    }

    let bytes = match att.download().await {
        Ok(b) => b,
        Err(e) => {
            warn!("⚠️ [첨부 다운로드 실패] {}: {}", att.filename, e);
            return None;
        }
    };

    if bytes.len() > MAX_ATTACHMENT_BYTES {
        warn!(
            "⚠️ [첨부 수신 스킵] 실제 다운로드 크기 초과: {} ({})",
            att.filename,
            format_file_size(bytes.len() as u64)
        );
        return None;
    }

    if let Err(e) = tokio::fs::write(&local_path, &bytes).await {
        warn!(
            "⚠️ [첨부 파일 저장 실패] {}: {}",
            local_path.display(),
            e
        );
        return None;
    }

    info!(
        "📎 [첨부 저장 완료] [{}] {} ({}) -> {}",
        source_label,
        att.filename,
        format_file_size(bytes.len() as u64),
        local_path.display()
    );

    Some(SavedAttachment {
        source_label: source_label.to_string(),
        filename: att.filename.clone(),
        local_path,
        size_bytes: bytes.len() as u64,
        is_image,
    })
}

fn format_msg_timestamp_kst(msg: &serenity::Message) -> String {
    let unix_ts = msg.timestamp.unix_timestamp();
    let dt = DateTime::<Utc>::from_timestamp(unix_ts, 0).unwrap_or_else(Utc::now);
    (dt + ChronoDuration::hours(9))
        .format("%H:%M:%S")
        .to_string()
}

fn build_message_text_with_embeds(msg: &serenity::Message) -> String {
    let mut parts: Vec<String> = Vec::new();
    let trimmed = msg.content.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }

    for embed in &msg.embeds {
        let mut embed_bits: Vec<String> = Vec::new();
        if let Some(ref title) = embed.title {
            if !title.trim().is_empty() {
                embed_bits.push(title.trim().to_string());
            }
        }
        if let Some(ref url) = embed.url {
            if !url.trim().is_empty() {
                embed_bits.push(url.trim().to_string());
            }
        }
        if !embed_bits.is_empty() {
            parts.push(format!("[임베드: {}]", embed_bits.join(" | ")));
        }
    }

    SafetyGuard::mask_secrets(&parts.join(" "))
}

async fn collect_history_and_attachments(
    ctx: &serenity::Context,
    channel_id: serenity::ChannelId,
    before_msg_id: Option<serenity::MessageId>,
    dir: &Path,
    seen_ids: &mut HashSet<u64>,
    saved: &mut Vec<SavedAttachment>,
) -> Vec<HistoryEntry> {
    let mut query = serenity::GetMessages::new().limit(HISTORY_FETCH_LIMIT);
    if let Some(before) = before_msg_id {
        query = query.before(before);
    }

    let mut messages = match channel_id.messages(&ctx.http, query).await {
        Ok(m) => m,
        Err(e) => {
            debug!("최근 채널 히스토리 조회 생략 ({}): {}", channel_id.get(), e);
            return Vec::new();
        }
    };

    // 최신 메시지 우선으로 순회하여 직전 사용자 첨부 파일 최대 MAX_HISTORY_ATTACHMENTS건 수집
    let mut history_att_count = 0usize;
    for hist_msg in &messages {
        if hist_msg.author.bot || hist_msg.attachments.is_empty() {
            continue;
        }
        for att in &hist_msg.attachments {
            if history_att_count >= MAX_HISTORY_ATTACHMENTS {
                break;
            }
            if !seen_ids.insert(att.id.get()) {
                continue;
            }
            if let Some(file) = download_attachment(att, "직전 메시지", dir).await {
                saved.push(file);
                history_att_count += 1;
            }
        }
        if history_att_count >= MAX_HISTORY_ATTACHMENTS {
            break;
        }
    }

    // 히스토리 텍스트는 시간순(오래된 순)으로 정렬
    messages.reverse();
    messages
        .into_iter()
        .map(|m| HistoryEntry {
            timestamp_kst: format_msg_timestamp_kst(&m),
            author: m.author.name.clone(),
            content: build_message_text_with_embeds(&m),
            attachment_names: m.attachments.iter().map(|a| a.filename.clone()).collect(),
        })
        .collect()
}

/// 일반 메시지 / 이모지 리액션 대상 메시지 기반 첨부·히스토리 컨텍스트를 생성합니다.
pub async fn build_message_context(
    ctx: &serenity::Context,
    msg: &serenity::Message,
    user_prompt: &str,
) -> EnrichedContext {
    let dir = upload_dir();
    cleanup_old_uploads(&dir, retention_hours());

    let mut seen_ids: HashSet<u64> = HashSet::new();
    let mut saved: Vec<SavedAttachment> = Vec::new();

    // 1. 현재 메시지 첨부 파일
    for att in msg.attachments.iter().take(MAX_CURRENT_ATTACHMENTS) {
        if seen_ids.insert(att.id.get()) {
            if let Some(file) = download_attachment(att, "현재 메시지", &dir).await {
                saved.push(file);
            }
        }
    }

    // 2. 답장(Reply) 대상 메시지의 첨부 파일
    if let Some(ref referenced) = msg.referenced_message {
        for att in referenced
            .attachments
            .iter()
            .take(MAX_REFERENCED_ATTACHMENTS)
        {
            if seen_ids.insert(att.id.get()) {
                if let Some(file) = download_attachment(att, "답장 대상 메시지", &dir).await {
                    saved.push(file);
                }
            }
        }
    }

    // 3. 최근 채널 히스토리 및 직전 사용자 첨부 파일
    let history = collect_history_and_attachments(
        ctx,
        msg.channel_id,
        Some(msg.id),
        &dir,
        &mut seen_ids,
        &mut saved,
    )
    .await;

    let history_count = history.len();
    let prompt = format_enriched_prompt(user_prompt, &history, &saved);
    EnrichedContext {
        prompt,
        saved_attachments: saved,
        history_count,
    }
}

/// `/ask` 슬래시 커맨드용 채널 히스토리·첨부 컨텍스트를 생성합니다.
pub async fn build_channel_context(
    ctx: &serenity::Context,
    channel_id: serenity::ChannelId,
    extra_attachment: Option<&serenity::Attachment>,
    user_prompt: &str,
) -> EnrichedContext {
    let dir = upload_dir();
    cleanup_old_uploads(&dir, retention_hours());

    let mut seen_ids: HashSet<u64> = HashSet::new();
    let mut saved: Vec<SavedAttachment> = Vec::new();

    if let Some(att) = extra_attachment {
        if seen_ids.insert(att.id.get()) {
            if let Some(file) = download_attachment(att, "현재 메시지", &dir).await {
                saved.push(file);
            }
        }
    }

    let history =
        collect_history_and_attachments(ctx, channel_id, None, &dir, &mut seen_ids, &mut saved)
            .await;

    let history_count = history.len();
    let prompt = format_enriched_prompt(user_prompt, &history, &saved);
    EnrichedContext {
        prompt,
        saved_attachments: saved,
        history_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn test_sanitize_filename_blocks_path_traversal() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\temp\\a b?.png"), "a_b_.png");
        assert_eq!(sanitize_filename("...///"), "attachment.bin");
        assert_eq!(sanitize_filename("스크린샷 2026.png"), "스크린샷_2026.png");
    }

    #[test]
    fn test_is_image_attachment() {
        assert!(is_image_attachment("shot.png", None));
        assert!(is_image_attachment("photo.JPEG", None));
        assert!(is_image_attachment("blob", Some("image/webp")));
        assert!(!is_image_attachment("log.txt", Some("text/plain")));
    }

    #[test]
    fn test_format_file_size() {
        assert_eq!(format_file_size(512), "512 B");
        assert_eq!(format_file_size(2048), "2.0 KB");
        assert_eq!(format_file_size(2 * 1024 * 1024), "2.00 MB");
    }

    #[test]
    fn test_format_enriched_prompt_with_history_and_attachments() {
        assert_eq!(format_enriched_prompt("hello", &[], &[]), "hello");

        let history = vec![
            HistoryEntry {
                timestamp_kst: "18:10:00".to_string(),
                author: "alice".to_string(),
                content: "https://example.com/auth".to_string(),
                attachment_names: vec!["error.png".to_string()],
            },
            HistoryEntry {
                timestamp_kst: "18:11:00".to_string(),
                author: "orbital".to_string(),
                content: "확인하겠습니다.".to_string(),
                attachment_names: vec![],
            },
        ];
        let attachments = vec![SavedAttachment {
            source_label: "직전 메시지".to_string(),
            filename: "error.png".to_string(),
            local_path: PathBuf::from("/tmp/orbital/uploads/123_error.png"),
            size_bytes: 10240,
            is_image: true,
        }];

        let out = format_enriched_prompt("저건 로그인 이슈인가?", &history, &attachments);
        assert!(out.contains("=== [Discord Channel Recent History] ==="));
        assert!(out.contains("https://example.com/auth"));
        assert!(out.contains("📎 [첨부: error.png]"));
        assert!(out.contains("=== [첨부 파일 목록] ==="));
        assert!(out.contains("/tmp/orbital/uploads/123_error.png"));
        assert!(out.contains("read_file"));
        assert!(out.contains("=== [현재 사용자 요청] ===\n저건 로그인 이슈인가?"));
    }

    #[test]
    fn test_cleanup_old_uploads_keeps_fresh_files() {
        let dir = std::env::temp_dir().join(format!("orbital_ctx_test_{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fresh.png");
        fs::write(&file, b"png").unwrap();

        cleanup_old_uploads(&dir, 24);
        assert!(file.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
