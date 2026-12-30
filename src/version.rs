/// 컴파일 시 build.rs에서 주입된 빌드 버전 (형식: vYYYY.MM.DD-buildN)
pub const VERSION: &str = env!("ORBITAL_VERSION");
/// 컴파일 시점의 Git 짧은 커밋 해시 (미커밋 변경 시 -dirty 포함)
pub const GIT_COMMIT: &str = env!("ORBITAL_GIT_COMMIT");
/// 컴파일 완료 시각 (KST)
pub const BUILD_TIME: &str = env!("ORBITAL_BUILD_TIME");

/// 상세 CLI 버전 문자열을 반환합니다.
pub fn format_cli_version() -> String {
    format!(
        "orbital {} (commit: {}, built: {})",
        VERSION, GIT_COMMIT, BUILD_TIME
    )
}

/// CLI 사용법 안내 문자열을 반환합니다.
pub fn format_cli_help() -> String {
    format!(
        "Orbital Core v2 (Rust) - {ver}\n\n\
사용법:\n\
  orbital                 Discord 오케스트레이터 실행\n\
  orbital --version       상세 버전 정보 출력 (별칭: -V, version)\n\
  orbital version --short 버전 문자열만 출력 (별칭: --short-version)\n\
  orbital --help          도움말 출력 (별칭: -h, help)",
        ver = VERSION
    )
}

/// CLI 인자를 확인하여 버전/도움말 출력이 필요한 경우 출력 문자열을 반환합니다.
/// 봇 본체 실행이 필요한 경우 None을 반환합니다.
pub fn handle_cli_args(args: &[String]) -> Option<String> {
    match args.first().map(|s| s.as_str()) {
        Some("--version" | "-V" | "version") => {
            if args.get(1).map(|s| s.as_str()) == Some("--short") {
                Some(VERSION.to_string())
            } else {
                Some(format_cli_version())
            }
        }
        Some("--short-version") => Some(VERSION.to_string()),
        Some("--help" | "-h" | "help") => Some(format_cli_help()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn test_version_format_matches_spec() {
        let re = Regex::new(r"^v\d{4}\.\d{2}\.\d{2}-build\d+$").unwrap();
        assert!(
            re.is_match(VERSION),
            "버전 형식이 vYYYY.MM.DD-buildN 규칙과 일치하지 않습니다: {}",
            VERSION
        );
    }

    #[test]
    fn test_handle_cli_args() {
        let to_args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        for flag in ["--version", "-V", "version"] {
            let out = handle_cli_args(&to_args(&[flag])).expect("버전 출력이 반환되어야 합니다");
            assert!(out.starts_with("orbital v"));
            assert!(out.contains(VERSION));
            assert!(out.contains(GIT_COMMIT));
        }

        assert_eq!(
            handle_cli_args(&to_args(&["version", "--short"])).as_deref(),
            Some(VERSION)
        );
        assert_eq!(
            handle_cli_args(&to_args(&["--short-version"])).as_deref(),
            Some(VERSION)
        );

        let help = handle_cli_args(&to_args(&["--help"])).expect("도움말이 반환되어야 합니다");
        assert!(help.contains("--version"));
        assert!(help.contains(VERSION));

        assert!(handle_cli_args(&[]).is_none());
    }
}
