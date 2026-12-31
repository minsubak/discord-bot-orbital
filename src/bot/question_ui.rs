use crate::bot::routing;
use crate::config::Config;
use futures::StreamExt;
use poise::serenity_prelude as serenity;
use regex::Regex;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;
use tracing::{debug, warn};

/// 에이전트 프롬프트에 주입되는 Discord 대화형 질문 프로토콜 안내문
pub const INTERACTIVE_QUESTION_PROTOCOL_PROMPT: &str = r#"=== [Interactive Discord Question Protocol] ===
You are communicating via Discord. CLI-only interactive tools like `ask_question` do NOT pause for input here.
Whenever essential requirements are ambiguous or user confirmation among clear choices is needed before proceeding:
• Do NOT call CLI `ask_question` and do NOT guess blindly.
• Briefly explain the decision needed and end your response with a fenced `orbital-question` JSON block:
```orbital-question
{
  "questions": [
    {
      "question": "간결한 질문 내용",
      "options": ["(Recommended) 추천 선택지", "대안 선택지 2"],
      "multi_select": false
    }
  ]
}
```
• Discord renders interactive Buttons / Dropdown Select Menus and automatically resumes your session with the user's answer.
• Only emit `orbital-question` when real clarification/choice is needed (max 4 questions, 2-10 concise options each)."#;

static QUESTION_BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?si)```orbital-question\s*\r?\n(.*?)```").expect("valid orbital-question regex")
});

#[derive(Debug, Clone, Deserialize)]
pub struct QuestionItem {
    pub question: String,
    pub options: Vec<String>,
    #[serde(default, alias = "is_multi_select")]
    pub multi_select: bool,
}

#[derive(Debug, Clone)]
pub struct QuestionPayload {
    pub questions: Vec<QuestionItem>,
}

#[derive(Debug, Deserialize)]
struct QuestionWrapper {
    questions: Vec<QuestionItem>,
}

/// 프롬프트 상단에 대화형 질문 프로토콜 지침을 결합합니다.
pub fn wrap_prompt_with_question_protocol(prompt: &str) -> String {
    format!(
        "{}\n\n=== [User Request] ===\n{}",
        INTERACTIVE_QUESTION_PROTOCOL_PROMPT, prompt
    )
}

fn truncate_single_line(text: &str, max_chars: usize) -> String {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let mut s: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn truncate_multiline(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn is_recommended_option(opt: &str) -> bool {
    let lower = opt.to_lowercase();
    lower.contains("(recommended)") || lower.contains("(추천)") || lower.contains("[추천]")
}

/// 응답 본문에서 ```orbital-question ... ``` 블록을 추출하여 (정제된 본문, Option<QuestionPayload>) 반환
pub fn parse_orbital_questions(text: &str) -> (String, Option<QuestionPayload>) {
    if text.is_empty() {
        return (String::new(), None);
    }

    let mut parsed_items: Vec<QuestionItem> = Vec::new();
    let mut found_block = false;

    for cap in QUESTION_BLOCK_RE.captures_iter(text) {
        found_block = true;
        let raw_json = match cap.get(1) {
            Some(m) => m.as_str().trim(),
            None => continue,
        };
        if raw_json.is_empty() {
            continue;
        }

        let raw_items: Vec<QuestionItem> =
            if let Ok(wrapper) = serde_json::from_str::<QuestionWrapper>(raw_json) {
                wrapper.questions
            } else if let Ok(single) = serde_json::from_str::<QuestionItem>(raw_json) {
                vec![single]
            } else if let Ok(list) = serde_json::from_str::<Vec<QuestionItem>>(raw_json) {
                list
            } else {
                warn!("orbital-question JSON 파싱 실패");
                continue;
            };

        for q in raw_items {
            let q_text = q.question.trim().to_string();
            if q_text.is_empty() {
                continue;
            }
            let mut seen = HashSet::new();
            let mut options = Vec::new();
            for opt in q.options {
                let clean_opt = opt.trim().to_string();
                if !clean_opt.is_empty() && seen.insert(clean_opt.clone()) {
                    options.push(clean_opt);
                }
                if options.len() >= 25 {
                    break;
                }
            }
            if options.len() < 2 {
                continue;
            }
            parsed_items.push(QuestionItem {
                question: q_text,
                options,
                multi_select: q.multi_select,
            });
            if parsed_items.len() >= 4 {
                break;
            }
        }
        if parsed_items.len() >= 4 {
            break;
        }
    }

    if !found_block || parsed_items.is_empty() {
        return (text.to_string(), None);
    }

    let cleaned = QUESTION_BLOCK_RE.replace_all(text, "").trim().to_string();
    (
        cleaned,
        Some(QuestionPayload {
            questions: parsed_items,
        }),
    )
}

/// 사용자 선택 결과를 에이전트 후속 프롬프트 문자열로 포맷팅합니다.
pub fn format_answers_prompt(
    payload: &QuestionPayload,
    answers: &HashMap<usize, Vec<String>>,
) -> String {
    let mut lines = vec!["[대화형 질문 응답]".to_string()];
    for (idx, item) in payload.questions.iter().enumerate() {
        let ans_str = match answers.get(&idx) {
            Some(sel) if !sel.is_empty() => sel.join(", "),
            _ => "(미선택)".to_string(),
        };
        lines.push(format!("• Q{}. {}", idx + 1, item.question));
        lines.push(format!("  → 선택: {}", ans_str));
    }
    lines.push(String::new());
    lines.push("위 선택 내용을 바탕으로 작업을 이어서 진행해 주세요.".to_string());
    lines.join("\n")
}

pub fn build_question_embed(
    payload: &QuestionPayload,
    selections: &HashMap<usize, Vec<String>>,
    agent_display_name: &str,
    status: &str,
    responder: Option<&str>,
) -> serenity::CreateEmbed {
    let (color, title) = match status {
        "answered" => (
            serenity::Colour::DARK_GREEN,
            format!("✅ [{}] 응답 접수 완료 — 작업 재개", agent_display_name),
        ),
        "cancelled" => (
            serenity::Colour::LIGHT_GREY,
            format!("❌ [{}] 질문 응답이 취소되었습니다", agent_display_name),
        ),
        "timeout" => (
            serenity::Colour::ORANGE,
            format!(
                "⏱️ [{}] 질문 응답 시간이 만료되었습니다",
                agent_display_name
            ),
        ),
        _ => (
            serenity::Colour::BLURPLE,
            format!("🤔 [{}] 확인이 필요한 질문이 있습니다", agent_display_name),
        ),
    };

    let mut embed = serenity::CreateEmbed::new().title(title).colour(color);

    for (idx, item) in payload.questions.iter().enumerate() {
        let mode_tag = if item.multi_select {
            " (복수 선택 가능)"
        } else {
            ""
        };
        let field_name =
            truncate_single_line(&format!("Q{}. {}{}", idx + 1, item.question, mode_tag), 256);

        let value = if let Some(sel) = selections.get(&idx).filter(|s| !s.is_empty()) {
            format!("✅ **선택됨:** {}", sel.join(", "))
        } else {
            let mut lines: Vec<String> = item
                .options
                .iter()
                .take(10)
                .enumerate()
                .map(|(i, opt)| format!("{}. {}", i + 1, opt))
                .collect();
            if item.options.len() > 10 {
                lines.push(format!(
                    "... 외 {}개 옵션 (드롭다운 확인)",
                    item.options.len() - 10
                ));
            }
            lines.join("\n")
        };

        embed = embed.field(field_name, truncate_multiline(&value, 1024), false);
    }

    let footer_text = match status {
        "answered" => format!(
            "응답자: {} • 에이전트가 작업을 이어서 진행합니다.",
            responder.unwrap_or("사용자")
        ),
        "cancelled" => format!("취소자: {}", responder.unwrap_or("사용자")),
        "timeout" => "계속 진행하려면 채팅으로 직접 답변을 입력해 주세요.".to_string(),
        _ => "아래 버튼 또는 드롭다운에서 항목을 선택해 주세요 • 제한시간 5분".to_string(),
    };

    embed.footer(serenity::CreateEmbedFooter::new(footer_text))
}

pub fn build_question_components(
    payload: &QuestionPayload,
    nonce: &str,
    disabled: bool,
) -> Vec<serenity::CreateActionRow> {
    let mut rows = Vec::new();
    if payload.questions.is_empty() {
        return rows;
    }

    if payload.questions.len() == 1 {
        let q0 = &payload.questions[0];
        if !q0.multi_select && q0.options.len() <= 4 {
            // Mode 1: 단일 질문 + 단일 선택 + 4개 이하 -> 1-클릭 버튼 UI
            let option_buttons: Vec<serenity::CreateButton> = q0
                .options
                .iter()
                .enumerate()
                .map(|(opt_idx, opt)| {
                    let style = if is_recommended_option(opt) {
                        serenity::ButtonStyle::Primary
                    } else {
                        serenity::ButtonStyle::Secondary
                    };
                    let label = truncate_single_line(&format!("{}. {}", opt_idx + 1, opt), 80);
                    serenity::CreateButton::new(format!("oq_btn_{}_{}_{}", nonce, 0, opt_idx))
                        .label(label)
                        .style(style)
                        .disabled(disabled)
                })
                .collect();
            rows.push(serenity::CreateActionRow::Buttons(option_buttons));

            let cancel_btn = serenity::CreateButton::new(format!("oq_cancel_{}", nonce))
                .label("❌ 취소")
                .style(serenity::ButtonStyle::Danger)
                .disabled(disabled);
            rows.push(serenity::CreateActionRow::Buttons(vec![cancel_btn]));
            return rows;
        } else {
            // Mode 2: 단일 질문 + 다중 선택 또는 5개 이상 -> 드롭다운
            rows.push(build_select_row(0, q0, nonce, disabled));
            let mut ctrl_btns = Vec::new();
            if q0.multi_select {
                ctrl_btns.push(
                    serenity::CreateButton::new(format!("oq_submit_{}", nonce))
                        .label("✅ 답변 제출")
                        .style(serenity::ButtonStyle::Success)
                        .disabled(disabled),
                );
            }
            ctrl_btns.push(
                serenity::CreateButton::new(format!("oq_cancel_{}", nonce))
                    .label("❌ 취소")
                    .style(serenity::ButtonStyle::Danger)
                    .disabled(disabled),
            );
            rows.push(serenity::CreateActionRow::Buttons(ctrl_btns));
            return rows;
        }
    }

    // Mode 3: 복수 질문 (최대 4개) -> 각 질문당 드롭다운 + 마지막 행 제출/취소
    for (q_idx, item) in payload.questions.iter().take(4).enumerate() {
        rows.push(build_select_row(q_idx, item, nonce, disabled));
    }
    let ctrl_btns = vec![
        serenity::CreateButton::new(format!("oq_submit_{}", nonce))
            .label("✅ 답변 제출")
            .style(serenity::ButtonStyle::Success)
            .disabled(disabled),
        serenity::CreateButton::new(format!("oq_cancel_{}", nonce))
            .label("❌ 취소")
            .style(serenity::ButtonStyle::Danger)
            .disabled(disabled),
    ];
    rows.push(serenity::CreateActionRow::Buttons(ctrl_btns));
    rows
}

fn build_select_row(
    q_idx: usize,
    item: &QuestionItem,
    nonce: &str,
    disabled: bool,
) -> serenity::CreateActionRow {
    let options: Vec<serenity::CreateSelectMenuOption> = item
        .options
        .iter()
        .take(25)
        .enumerate()
        .map(|(opt_idx, opt)| {
            let label = truncate_single_line(&format!("{}. {}", opt_idx + 1, opt), 100);
            let mut o = serenity::CreateSelectMenuOption::new(label, opt_idx.to_string());
            if is_recommended_option(opt) {
                o = o.description("추천 옵션");
            }
            o
        })
        .collect();

    let max_vals = if item.multi_select {
        options.len().min(25) as u8
    } else {
        1
    };

    let placeholder = truncate_single_line(&format!("Q{}. {}", q_idx + 1, item.question), 150);
    let menu = serenity::CreateSelectMenu::new(
        format!("oq_sel_{}_{}", nonce, q_idx),
        serenity::CreateSelectMenuKind::String { options },
    )
    .placeholder(placeholder)
    .min_values(1)
    .max_values(max_vals)
    .disabled(disabled);

    serenity::CreateActionRow::SelectMenu(menu)
}

/// 디스코드 채널에 인터랙티브 질문 Embed + 버튼/드롭다운을 전송하고 사용자 응답을 최대 5분간 대기합니다.
/// 사용자가 응답하면 Some((후속 프롬프트, 응답자 이름))을 반환하고, 취소/만료 시 None을 반환합니다.
pub async fn present_and_collect_question(
    ctx: &serenity::Context,
    channel_id: serenity::ChannelId,
    payload: &QuestionPayload,
    agent_display_name: &str,
    config: &Config,
) -> Option<(String, String)> {
    let nonce = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let mut selections: HashMap<usize, Vec<String>> = HashMap::new();

    let embed = build_question_embed(payload, &selections, agent_display_name, "waiting", None);
    let components = build_question_components(payload, &nonce, false);

    let mut msg = match channel_id
        .send_message(
            &ctx.http,
            serenity::CreateMessage::new()
                .embed(embed)
                .components(components),
        )
        .await
    {
        Ok(m) => m,
        Err(e) => {
            warn!("대화형 질문 UI 전송 실패: {}", e);
            return None;
        }
    };

    let single_auto_submit = payload.questions.len() == 1 && !payload.questions[0].multi_select;

    let mut collector = msg
        .await_component_interactions(&ctx.shard)
        .timeout(Duration::from_secs(300))
        .stream();

    let btn_prefix = format!("oq_btn_{}_", nonce);
    let sel_prefix = format!("oq_sel_{}_", nonce);
    let submit_id = format!("oq_submit_{}", nonce);
    let cancel_id = format!("oq_cancel_{}", nonce);

    while let Some(interaction) = collector.next().await {
        if !routing::is_user_allowed(
            ctx,
            interaction.guild_id,
            interaction.user.id,
            interaction.member.as_ref().map(|m| m.roles.as_slice()),
            config,
        )
        .await
        {
            let _ = interaction
                .create_response(
                    &ctx.http,
                    serenity::CreateInteractionResponse::Message(
                        serenity::CreateInteractionResponseMessage::new()
                            .content(routing::ACCESS_DENIED_MESSAGE)
                            .ephemeral(true),
                    ),
                )
                .await;
            continue;
        }

        let custom_id = interaction.data.custom_id.as_str();
        let responder = interaction.user.name.clone();

        if custom_id == cancel_id {
            let done_embed = build_question_embed(
                payload,
                &selections,
                agent_display_name,
                "cancelled",
                Some(&responder),
            );
            let disabled_rows = build_question_components(payload, &nonce, true);
            let _ = interaction
                .create_response(
                    &ctx.http,
                    serenity::CreateInteractionResponse::UpdateMessage(
                        serenity::CreateInteractionResponseMessage::new()
                            .embed(done_embed)
                            .components(disabled_rows),
                    ),
                )
                .await;
            return None;
        }

        if let Some(rest) = custom_id.strip_prefix(&btn_prefix) {
            let parts: Vec<&str> = rest.split('_').collect();
            if parts.len() == 2 {
                if let (Ok(q_idx), Ok(opt_idx)) =
                    (parts[0].parse::<usize>(), parts[1].parse::<usize>())
                {
                    if let Some(opt_text) = payload
                        .questions
                        .get(q_idx)
                        .and_then(|q| q.options.get(opt_idx))
                    {
                        selections.insert(q_idx, vec![opt_text.clone()]);
                        let done_embed = build_question_embed(
                            payload,
                            &selections,
                            agent_display_name,
                            "answered",
                            Some(&responder),
                        );
                        let disabled_rows = build_question_components(payload, &nonce, true);
                        let _ = interaction
                            .create_response(
                                &ctx.http,
                                serenity::CreateInteractionResponse::UpdateMessage(
                                    serenity::CreateInteractionResponseMessage::new()
                                        .embed(done_embed)
                                        .components(disabled_rows),
                                ),
                            )
                            .await;
                        let prompt = format_answers_prompt(payload, &selections);
                        return Some((prompt, responder));
                    }
                }
            }
        } else if let Some(q_idx_str) = custom_id.strip_prefix(&sel_prefix) {
            if let Ok(q_idx) = q_idx_str.parse::<usize>() {
                if let serenity::ComponentInteractionDataKind::StringSelect { values } =
                    &interaction.data.kind
                {
                    let mut chosen = Vec::new();
                    if let Some(q) = payload.questions.get(q_idx) {
                        for val in values {
                            if let Ok(opt_idx) = val.parse::<usize>() {
                                if let Some(text) = q.options.get(opt_idx) {
                                    chosen.push(text.clone());
                                }
                            }
                        }
                    }
                    selections.insert(q_idx, chosen);

                    if single_auto_submit {
                        let done_embed = build_question_embed(
                            payload,
                            &selections,
                            agent_display_name,
                            "answered",
                            Some(&responder),
                        );
                        let disabled_rows = build_question_components(payload, &nonce, true);
                        let _ = interaction
                            .create_response(
                                &ctx.http,
                                serenity::CreateInteractionResponse::UpdateMessage(
                                    serenity::CreateInteractionResponseMessage::new()
                                        .embed(done_embed)
                                        .components(disabled_rows),
                                ),
                            )
                            .await;
                        let prompt = format_answers_prompt(payload, &selections);
                        return Some((prompt, responder));
                    } else {
                        let wait_embed = build_question_embed(
                            payload,
                            &selections,
                            agent_display_name,
                            "waiting",
                            None,
                        );
                        let active_rows = build_question_components(payload, &nonce, false);
                        let _ = interaction
                            .create_response(
                                &ctx.http,
                                serenity::CreateInteractionResponse::UpdateMessage(
                                    serenity::CreateInteractionResponseMessage::new()
                                        .embed(wait_embed)
                                        .components(active_rows),
                                ),
                            )
                            .await;
                    }
                }
            }
        } else if custom_id == submit_id {
            if selections.is_empty() {
                let _ = interaction
                    .create_response(
                        &ctx.http,
                        serenity::CreateInteractionResponse::Message(
                            serenity::CreateInteractionResponseMessage::new()
                                .content("최소 1개 이상의 항목을 선택한 뒤 제출해 주세요.")
                                .ephemeral(true),
                        ),
                    )
                    .await;
                continue;
            }
            let done_embed = build_question_embed(
                payload,
                &selections,
                agent_display_name,
                "answered",
                Some(&responder),
            );
            let disabled_rows = build_question_components(payload, &nonce, true);
            let _ = interaction
                .create_response(
                    &ctx.http,
                    serenity::CreateInteractionResponse::UpdateMessage(
                        serenity::CreateInteractionResponseMessage::new()
                            .embed(done_embed)
                            .components(disabled_rows),
                    ),
                )
                .await;
            let prompt = format_answers_prompt(payload, &selections);
            return Some((prompt, responder));
        }
    }

    // 타임아웃 처리
    debug!("대화형 질문 UI 응답 시간 만료");
    let timeout_embed =
        build_question_embed(payload, &selections, agent_display_name, "timeout", None);
    let disabled_rows = build_question_components(payload, &nonce, true);
    let _ = msg
        .edit(
            &ctx.http,
            serenity::EditMessage::new()
                .embed(timeout_embed)
                .components(disabled_rows),
        )
        .await;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_multi_question_payload() {
        let sample = r#"작업을 시작하기 전에 선택해 주세요.

```orbital-question
{
  "questions": [
    {
      "question": "어떤 DB를 사용할까요?",
      "options": ["(Recommended) PostgreSQL", "SQLite"],
      "multi_select": false
    },
    {
      "question": "추가 기능",
      "options": ["Redis", "Metrics", "Logging"],
      "is_multi_select": true
    }
  ]
}
```"#;
        let (cleaned, payload) = parse_orbital_questions(sample);
        assert!(!cleaned.contains("orbital-question"));
        assert!(cleaned.contains("작업을 시작하기 전에"));
        let p = payload.expect("payload should parse");
        assert_eq!(p.questions.len(), 2);
        assert!(!p.questions[0].multi_select);
        assert!(p.questions[1].multi_select);
    }

    #[test]
    fn test_parse_malformed_json_fallback() {
        let bad = "안내\n```orbital-question\n{bad json}\n```";
        let (cleaned, payload) = parse_orbital_questions(bad);
        assert!(payload.is_none());
        assert_eq!(cleaned, bad);
    }

    #[test]
    fn test_format_answers_prompt() {
        let payload = QuestionPayload {
            questions: vec![QuestionItem {
                question: "배포 환경은?".to_string(),
                options: vec!["Docker".to_string(), "K3s".to_string()],
                multi_select: false,
            }],
        };
        let mut answers = HashMap::new();
        answers.insert(0, vec!["K3s".to_string()]);
        let prompt = format_answers_prompt(&payload, &answers);
        assert!(prompt.contains("[대화형 질문 응답]"));
        assert!(prompt.contains("→ 선택: K3s"));
    }

    #[test]
    fn test_build_components_button_vs_select() {
        let single_small = QuestionPayload {
            questions: vec![QuestionItem {
                question: "선택?".to_string(),
                options: vec!["(Recommended) A".to_string(), "B".to_string()],
                multi_select: false,
            }],
        };
        let rows = build_question_components(&single_small, "abcd1234", false);
        assert_eq!(rows.len(), 2); // 옵션 버튼 행 + 취소 버튼 행

        let multi_q = QuestionPayload {
            questions: vec![
                QuestionItem {
                    question: "Q1".to_string(),
                    options: vec!["A".to_string(), "B".to_string()],
                    multi_select: false,
                },
                QuestionItem {
                    question: "Q2".to_string(),
                    options: vec!["C".to_string(), "D".to_string()],
                    multi_select: true,
                },
            ],
        };
        let rows2 = build_question_components(&multi_q, "abcd1234", false);
        assert_eq!(rows2.len(), 3); // Select 2행 + Submit/Cancel 버튼 행
    }
}
