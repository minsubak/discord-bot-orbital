use crate::bot::webhook::{FenceTracker, FenceTransition};
use chrono::{Duration as ChronoDuration, Utc};
use poise::serenity_prelude as serenity;
use std::collections::{HashMap, HashSet};
use tracing::{info, warn};

const MAX_CODE_FILES: usize = 5;
const MAX_TOTAL_ATTACHMENTS: usize = 10;

/// Discord 첨부 파일로 내보낼 단일 산출물입니다.
#[derive(Debug, Clone)]
pub struct DeliverableFile {
    pub filename: String,
    pub bytes: Vec<u8>,
    #[allow(dead_code)]
    pub label: String,
}

fn lang_to_meta(lang: &str) -> Option<(&'static str, &'static str)> {
    match lang.trim().to_lowercase().as_str() {
        "bash" | "sh" | "shell" | "zsh" => Some(("command", "sh")),
        "python" | "py" => Some(("script", "py")),
        "rust" | "rs" => Some(("code", "rs")),
        "sql" => Some(("query", "sql")),
        "yaml" | "yml" => Some(("config", "yaml")),
        "json" => Some(("data", "json")),
        "toml" => Some(("config", "toml")),
        "env" | "dotenv" => Some(("config", "env")),
        "ini" | "service" | "systemd" => Some(("service", "ini")),
        "dockerfile" => Some(("container", "Dockerfile")),
        "md" | "markdown" => Some(("document", "md")),
        "js" | "javascript" => Some(("script", "js")),
        "ts" | "typescript" => Some(("script", "ts")),
        "go" => Some(("code", "go")),
        _ => None,
    }
}

fn is_meaningful_block(ext: &str, body: &str) -> bool {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return false;
    }
    let line_count = trimmed.lines().count();
    let char_count = trimmed.chars().count();
    if ext == "sh" {
        line_count >= 2 || char_count >= 60
    } else {
        line_count >= 3 || char_count >= 120
    }
}

fn kst_timestamp_compact() -> String {
    (Utc::now() + ChronoDuration::hours(9))
        .format("%Y%m%d_%H%M%S")
        .to_string()
}

/// 응답 마크다운에서 실행 가능한 명령어/스크립트/설정 코드블록과
/// 임계치(full_markdown_threshold) 초과 시 전체 마크다운 원문(`.md`)을 파일로 추출합니다.
pub fn extract_deliverables(markdown: &str, full_markdown_threshold: usize) -> Vec<DeliverableFile> {
    let mut files: Vec<DeliverableFile> = Vec::new();
    let mut seen_bodies: HashSet<String> = HashSet::new();
    let mut counters: HashMap<&'static str, usize> = HashMap::new();

    // 1. 코드/명령어 블록 스캔 (공통 FenceTracker로 4-백틱 및 3-백틱 markdown 중첩 블록 원형 보존)
    let mut tracker = FenceTracker::default();
    let mut current_lang = String::new();
    let mut buf: Vec<&str> = Vec::new();

    let mut flush_block = |lang: &str, lines: &[&str]| {
        if files.len() >= MAX_CODE_FILES {
            return;
        }
        let lang_norm = lang
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_lowercase();
        // 내부 프로토콜 블록 및 일반 텍스트 블록 제외
        if lang_norm == "orbital-question" {
            return;
        }
        if let Some((prefix, ext)) = lang_to_meta(&lang_norm) {
            let body = lines.join("\n");
            if is_meaningful_block(ext, &body) && seen_bodies.insert(body.trim().to_string()) {
                let count = counters.entry(ext).or_insert(0);
                *count += 1;

                let filename = if ext == "Dockerfile" {
                    format!("orbital_{}_{}.Dockerfile", prefix, count)
                } else {
                    format!("orbital_{}_{}.{}", prefix, count, ext)
                };
                let mut content = body;
                if !content.ends_with('\n') {
                    content.push('\n');
                }
                files.push(DeliverableFile {
                    filename,
                    bytes: content.into_bytes(),
                    label: prefix.to_string(),
                });
            }
        }
    };

    for line in markdown.lines() {
        match tracker.feed(line) {
            FenceTransition::Opened { info } => {
                current_lang = info.to_string();
                buf.clear();
            }
            FenceTransition::Inside | FenceTransition::NestedFence { .. } => {
                buf.push(line);
            }
            FenceTransition::Closed => {
                flush_block(&current_lang, &buf);
                buf.clear();
                current_lang.clear();
            }
            FenceTransition::Outside => {}
        }
    }

    // 닫힘 펜스 없이 끝난(EOF) 미완료 블록도 유실하지 않고 산출물로 보존
    if tracker.is_open() {
        flush_block(&current_lang, &buf);
    }

    // 2. 2,000자(안전 임계치) 초과 장문 응답은 전체 원문을 .md 파일로 별도 첨부
    if markdown.chars().count() > full_markdown_threshold && files.len() < MAX_TOTAL_ATTACHMENTS {
        let filename = format!("orbital_response_{}.md", kst_timestamp_compact());
        let mut full_md = markdown.to_string();
        if !full_md.ends_with('\n') {
            full_md.push('\n');
        }
        files.push(DeliverableFile {
            filename,
            bytes: full_md.into_bytes(),
            label: "markdown".to_string(),
        });
    }

    files
}

/// 추출된 산출물 파일들을 단일 Discord 메시지에 묶어 첨부 전송합니다.
pub async fn send_deliverables(
    http: &serenity::Http,
    channel_id: serenity::ChannelId,
    files: &[DeliverableFile],
) {
    if files.is_empty() {
        return;
    }

    let capped = &files[..files.len().min(MAX_TOTAL_ATTACHMENTS)];
    let names: Vec<&str> = capped.iter().map(|f| f.filename.as_str()).collect();
    let summary = format!(
        "📦 **[산출물 파일 첨부]** {}건 ({})",
        capped.len(),
        names.join(", ")
    );

    let attachments: Vec<serenity::CreateAttachment> = capped
        .iter()
        .map(|f| serenity::CreateAttachment::bytes(f.bytes.clone(), f.filename.clone()))
        .collect();

    let message = serenity::CreateMessage::new()
        .content(summary)
        .add_files(attachments);

    match channel_id.send_message(http, message).await {
        Ok(_) => {
            info!(
                "📦 [산출물 첨부 완료] 채널 {}, {}건: {}",
                channel_id.get(),
                capped.len(),
                names.join(", ")
            );
        }
        Err(e) => {
            warn!(
                "⚠️ [산출물 첨부 실패] 채널 {}: {}",
                channel_id.get(),
                e
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_shell_and_code_blocks_filters_noise() {
        let md = r#"
안내 문장입니다.

```bash
ls
```

```bash
cd /workspace/discord-bot-orbital
cargo build --release
```

```text
단순 로그 출력
여기는 제외되어야 함
```

```orbital-question
{"questions": [{"question": "q", "options": ["a", "b"]}]}
```

```python
def hello():
    print("hello")
    return True
```
"#;
        let files = extract_deliverables(md, 1900);
        let names: Vec<&str> = files.iter().map(|f| f.filename.as_str()).collect();
        assert_eq!(names, vec!["orbital_command_1.sh", "orbital_script_1.py"]);
    }

    #[test]
    fn test_extract_exports_full_markdown_when_exceeding_threshold() {
        let md = "가".repeat(2000);
        let files = extract_deliverables(&md, 1900);
        assert_eq!(files.len(), 1);
        assert!(files[0].filename.starts_with("orbital_response_"));
        assert!(files[0].filename.ends_with(".md"));
        assert_eq!(String::from_utf8(files[0].bytes.clone()).unwrap().trim(), md);
    }

    #[test]
    fn test_extract_deduplicates_identical_blocks() {
        let md = r#"
```bash
echo line1
echo line2
```

```sh
echo line1
echo line2
```
"#;
        let files = extract_deliverables(md, 1900);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].filename, "orbital_command_1.sh");
    }

    #[test]
    fn test_extract_nested_four_backtick_markdown_intact() {
        let md = "````markdown\n# 이슈 리포트\n\n```text\nEOF 오류\n```\n\n```python\nprint(1)\n```\n````\n";
        let files = extract_deliverables(md, 1900);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].filename, "orbital_document_1.md");
        let body = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(body.contains("```text\nEOF 오류\n```"));
        assert!(body.contains("```python\nprint(1)\n```"));
    }

    #[test]
    fn test_extract_nested_three_backtick_markdown_intact() {
        let md = "```markdown\n# 이슈 리포트\n\n```text\nEOF 오류\n```\n\n```python\nprint(1)\n```\n\n## 조치 방안\n재배포 후 로그 확인\n```\n";
        let files = extract_deliverables(md, 1900);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].filename, "orbital_document_1.md");
        let body = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(body.contains("```text\nEOF 오류\n```"));
        assert!(body.contains("```python\nprint(1)\n```"));
        assert!(body.contains("## 조치 방안\n재배포 후 로그 확인"));
    }

    #[test]
    fn test_extract_unclosed_eof_block_is_preserved() {
        let md = "```markdown\n# 미닫힘 리포트\n\n```text\n중첩 로그\n```\n\n## 뒷내용\n끝까지 보존되어야 함";
        let files = extract_deliverables(md, 1900);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].filename, "orbital_document_1.md");
        let body = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(body.contains("## 뒷내용\n끝까지 보존되어야 함"));

        let question_only = "```orbital-question\n{\"questions\": [{\"question\": \"q\", \"options\": [\"a\", \"b\"]}]}\n";
        assert!(extract_deliverables(question_only, 1900).is_empty());
    }
}
