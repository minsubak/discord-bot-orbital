use std::env;
use std::path::PathBuf;
use std::process::Command;

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .env("TZ", "Asia/Seoul")
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8(output.stdout).ok()?.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn emit_git_rerun_hints() {
    println!("cargo:rerun-if-env-changed=ORBITAL_BUILD_VERSION");
    println!("cargo:rerun-if-env-changed=ORBITAL_BUILD_NUMBER");

    if let Some(git_dir_str) = run_cmd("git", &["rev-parse", "--git-dir"]) {
        let git_dir = PathBuf::from(git_dir_str);
        let head = git_dir.join("HEAD");
        if head.exists() {
            println!("cargo:rerun-if-changed={}", head.display());
        }
        let refs_heads = git_dir.join("refs").join("heads");
        if refs_heads.exists() {
            println!("cargo:rerun-if-changed={}", refs_heads.display());
        }
        let packed_refs = git_dir.join("packed-refs");
        if packed_refs.exists() {
            println!("cargo:rerun-if-changed={}", packed_refs.display());
        }
        let index = git_dir.join("index");
        if index.exists() {
            println!("cargo:rerun-if-changed={}", index.display());
        }
    }
}

fn compute_version() -> String {
    if let Ok(explicit) = env::var("ORBITAL_BUILD_VERSION") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    // 최신 커밋 날짜(KST) 기준 YYYY.MM.DD 추출, 실패 시 현재 날짜 fallback
    let (dot_date, dash_date) = match run_cmd(
        "git",
        &["log", "-1", "--format=%cd", "--date=format-local:%Y.%m.%d"],
    ) {
        Some(d) => {
            let dash = d.replace('.', "-");
            (d, dash)
        }
        None => {
            let d = run_cmd("date", &["+%Y.%m.%d"]).unwrap_or_else(|| "0000.00.00".to_string());
            let dash = d.replace('.', "-");
            (d, dash)
        }
    };

    // 푸시/빌드 넘버링 N: 환경변수 오버라이드 우선, 없으면 해당 날짜 커밋 누적 순번(최소 1)
    let build_num: u64 = env::var("ORBITAL_BUILD_NUMBER")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| {
            run_cmd(
                "git",
                &[
                    "log",
                    "-n",
                    "200",
                    "--format=%cd",
                    "--date=format-local:%Y-%m-%d",
                ],
            )
            .map(|dates| {
                let cnt = dates
                    .lines()
                    .filter(|line| line.trim() == dash_date)
                    .count() as u64;
                cnt.max(1)
            })
            .unwrap_or(1)
        });

    format!("v{}-build{}", dot_date, build_num)
}

fn compute_git_commit() -> String {
    let sha =
        run_cmd("git", &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let is_dirty = run_cmd("git", &["status", "--porcelain"])
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if is_dirty && sha != "unknown" {
        format!("{}-dirty", sha)
    } else {
        sha
    }
}

fn compute_build_time() -> String {
    run_cmd("date", &["+%Y-%m-%d %H:%M:%S KST"]).unwrap_or_else(|| "unknown".to_string())
}

fn main() {
    emit_git_rerun_hints();

    let version = compute_version();
    let commit = compute_git_commit();
    let build_time = compute_build_time();

    println!("cargo:rustc-env=ORBITAL_VERSION={}", version);
    println!("cargo:rustc-env=ORBITAL_GIT_COMMIT={}", commit);
    println!("cargo:rustc-env=ORBITAL_BUILD_TIME={}", build_time);
}
