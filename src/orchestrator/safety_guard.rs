use regex::Regex;
use std::sync::LazyLock;
use tracing::warn;

static DANGEROUS_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // 파괴적 시스템 명령어
        Regex::new(r"(?i)\brm\s+-[rf]{1,2}\s+[/~]").unwrap(),
        Regex::new(r"(?i)\brm\s+--no-preserve-root\b").unwrap(),
        Regex::new(r"(?i)\bmkfs(?:\.\w+)?\b").unwrap(),
        Regex::new(r"(?i)\bdd\s+if=.*of=/dev/(?:sd|hd|nvme|vd)").unwrap(),
        // 시스템 종료 및 재부팅 명령어 (실제 CLI 명령어 문맥에 한정: 단순 자연어/로그 문맥의 'shutdown' 제외)
        Regex::new(
            r"(?i)\b(?:sudo\s+)?(?:/sbin/|/usr/sbin/)?shutdown(?:\s+(?:-[a-z\d]+|now|\+\d+))\b",
        )
        .unwrap(),
        Regex::new(
            r"(?i)\b(?:sudo\s+)?(?:/sbin/|/usr/sbin/)?(?:reboot|poweroff|halt)\b(?:\s+-[a-z\d]+)?",
        )
        .unwrap(),
        Regex::new(r"(?i)\b(?:sudo\s+)?init\s+[06]\b").unwrap(),
        Regex::new(r"(?i)\b(?:sudo\s+)?systemctl\s+(?:poweroff|reboot|halt)\b").unwrap(),
        Regex::new(r"(?i)\bgit\s+reset\s+--hard\b").unwrap(),
        // 사내 보안 정책: 무단 포트 스캔 차단
        Regex::new(r"(?i)\bnmap\b").unwrap(),
        Regex::new(r"(?i)\bmasscan\b").unwrap(),
        Regex::new(r"(?i)\bzmap\b").unwrap(),
        Regex::new(r"(?i)\brustscan\b").unwrap(),
        Regex::new(r"(?i)\bnc\s+.*-[a-z]*z").unwrap(),
    ]
});

static SECRET_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // Discord Bot Token (Bot token format: MT... / OD... / MTI...)
        Regex::new(r"[MNO][a-zA-Z\d_-]{23,26}\.[a-zA-Z\d_-]{6}\.[a-zA-Z\d_-]{27,38}").unwrap(),
        // OpenAI API Key
        Regex::new(r"sk-[a-zA-Z0-9_-]{32,64}").unwrap(),
        // Gemini API Key
        Regex::new(r"AIza[0-9A-Za-z-_]{35}").unwrap(),
        // Generic Secret Key assignment in scripts
        Regex::new(r#"(?i)(password|secret|token|api_key|privkey)\s*[:=]\s*['"][^'"]{8,}['"]"#)
            .unwrap(),
    ]
});

static CODE_BLOCK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)```.*?```").unwrap());

pub struct SafetyGuard;

impl SafetyGuard {
    /// 사용자 프롬프트에 파괴적 명령이나 사내 금지 포트 스캔이 포함되어 있는지 검증
    pub fn validate_prompt(prompt: &str, caller_name: &str) -> Result<(), String> {
        // 첨부파일 컨텍스트 블록(로그 파일 등 분석 대상 데이터) 및 마크다운 코드 블록 제외
        // (분석 대상 로그 파일 본문에 'shutdown' 등의 단어가 포함되어 있어도 가드레일 오작동 방지)
        let clean_prompt = Self::sanitize_prompt_for_validation(prompt);

        for re in DANGEROUS_PATTERNS.iter() {
            if re.is_match(&clean_prompt) {
                warn!(
                    "🚨 [보안 가드레일 작동] 발신자: {}, 감지된 위험 패턴: {}",
                    caller_name,
                    re.as_str()
                );
                return Err(format!(
                    "🛑 **[보안 경고]** 실행이 차단되었습니다.\n\
                     사내 보안 규정 및 가드레일에 의해 파괴적 명령이나 포트 스캔(`{}`) 행위는 금지되어 있습니다.",
                    re.as_str()
                ));
            }
        }
        Ok(())
    }

    /// 보안 검증용 프롬프트 전처리: 첨부파일 내용 및 코드 블록 제외
    fn sanitize_prompt_for_validation(prompt: &str) -> String {
        let text_without_attachments =
            if let Some(idx) = prompt.find("=== [사용자 첨부 파일 목록] ===") {
                &prompt[..idx]
            } else {
                prompt
            };

        CODE_BLOCK_RE
            .replace_all(text_without_attachments, " ")
            .to_string()
    }

    /// 디스코드 출력 텍스트 내의 민감 정보(토큰, API 키)를 마스킹
    pub fn mask_secrets(text: &str) -> String {
        let mut masked = text.to_string();
        for re in SECRET_PATTERNS.iter() {
            masked = re.replace_all(&masked, "[REDACTED_SECRET]").to_string();
        }
        masked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_benign_shutdown_logs_allowed() {
        // Valheim 로그 실제 케이스
        let log_prompt = "로그 분석해줘:\nINFO odin: [Valheim] Auto Backup On Shutdown: 0\nNov 14 16:52:20 supervisord: valheim-server INFO - Shutdown complete";
        assert!(SafetyGuard::validate_prompt(log_prompt, "tester").is_ok());

        // 대화형 질문 케이스
        let question = "왜 서버가 갑자기 shutdown 되었는지 원인을 찾아줄래?";
        assert!(SafetyGuard::validate_prompt(question, "tester").is_ok());

        // 첨부파일 블록 내부에 shutdown/명령어가 들어있는 경우
        let attached_prompt = "이 파일 확인해봐\n=== [사용자 첨부 파일 목록] ===\n[첨부 소스/텍스트 파일: message.txt]\n```text\nshutdown\nshutdown -h now\n```";
        assert!(SafetyGuard::validate_prompt(attached_prompt, "tester").is_ok());
    }

    #[test]
    fn test_dangerous_commands_blocked() {
        // 실제 shutdown CLI 명령어는 여전히 엄격 차단
        assert!(
            SafetyGuard::validate_prompt("지금 당장 shutdown -h now 실행해", "tester").is_err()
        );
        assert!(SafetyGuard::validate_prompt("sudo shutdown now", "tester").is_err());
        assert!(SafetyGuard::validate_prompt("reboot", "tester").is_err());
        assert!(SafetyGuard::validate_prompt("systemctl poweroff", "tester").is_err());
        assert!(SafetyGuard::validate_prompt("rm -rf /", "tester").is_err());
        assert!(SafetyGuard::validate_prompt("nmap -sS 192.168.1.1", "tester").is_err());
    }
}
