//! In-app diagnostics and zero-backend GitHub bug reporting.

use std::collections::VecDeque;
use std::fmt;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{LazyLock, Mutex};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

const MAX_LINES: usize = 200;
const REPO_ISSUES_URL: &str = "https://github.com/oxidized-labs/SteamOxide/issues/new";
const MAX_URL_BYTES: usize = 6_500;
const CRASH_FILE: &str = "last_crash.txt";
const STEAMCLIENT_LOG_FILE: &str = "steamclient.log";
const MAX_STEAMCLIENT_LINES: usize = 120;
const MAX_STEAMCLIENT_BYTES: usize = 64 * 1024;

static RING: LazyLock<Mutex<VecDeque<String>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(MAX_LINES)));

/// Tracing layer that records the most recent log lines in memory.
pub struct RingLayer;

struct MsgVisitor {
    msg: String,
}

impl Visit for MsgVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            self.msg = format!("{value:?}");
        } else if !self.msg.is_empty() {
            self.msg.push_str(&format!(" {}={value:?}", field.name()));
        } else {
            self.msg = format!("{}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.msg = value.to_string();
        } else if !self.msg.is_empty() {
            self.msg.push_str(&format!(" {}={value}", field.name()));
        } else {
            self.msg = format!("{}={value}", field.name());
        }
    }
}

impl<S: Subscriber> Layer<S> for RingLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = MsgVisitor { msg: String::new() };
        event.record(&mut visitor);
        let meta = event.metadata();
        let line = format!("[{} {}] {}", meta.level(), meta.target(), visitor.msg);
        if let Ok(mut ring) = RING.lock() {
            if ring.len() >= MAX_LINES {
                ring.pop_front();
            }
            ring.push_back(line);
        }
    }
}

/// Returns recent scrubbed log lines joined by newlines.
pub fn recent_logs() -> String {
    let raw = RING
        .lock()
        .map(|r| r.iter().cloned().collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    scrub(&raw)
}

fn steamclient_log_path() -> Option<std::path::PathBuf> {
    for key in ["STEAMOXIDE_STEAMCLIENT_LOG", "STEAMINRUST_STEAMCLIENT_LOG"] {
        if let Some(p) = std::env::var_os(key) {
            return Some(std::path::PathBuf::from(p));
        }
    }
    Some(logs_dir()?.join(STEAMCLIENT_LOG_FILE))
}

/// Tails the most recent scrubbed lines from `steamclient.log`, if present.
pub fn steamclient_log_tail() -> String {
    let Some(path) = steamclient_log_path() else {
        return String::new();
    };
    read_log_tail(&path)
}

fn read_log_tail(path: &std::path::Path) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let Ok(meta) = file.metadata() else {
        return String::new();
    };
    let start = meta.len().saturating_sub(MAX_STEAMCLIENT_BYTES as u64);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_STEAMCLIENT_BYTES as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(MAX_STEAMCLIENT_LINES);
    scrub(&lines[from..].join("\n"))
}

fn crash_path() -> Option<std::path::PathBuf> {
    Some(logs_dir()?.join(CRASH_FILE))
}

/// Returns the directory holding local diagnostics (`steamclient.log`, `last_crash.txt`).
pub fn logs_dir() -> Option<std::path::PathBuf> {
    let dirs = directories::ProjectDirs::from("dev", "SteamOxide", "SteamOxide")?;
    Some(dirs.data_local_dir().to_path_buf())
}

/// Persists a scrubbed crash summary so the next launch can offer to report it.
pub fn record_panic(message: &str) {
    let Some(path) = crash_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = format!("{}\n\n--- recent logs ---\n{}", scrub(message), recent_logs());
    let _ = std::fs::write(path, body);
}

/// Loads and deletes the previous session's crash summary, if one exists.
pub fn take_last_crash() -> Option<String> {
    let path = crash_path()?;
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Scrubs home paths, SteamID64s, and secret or token values.
pub fn scrub(input: &str) -> String {
    let mut out = input.to_string();
    for env_key in ["USERPROFILE", "HOME"] {
        if let Ok(home) = std::env::var(env_key) {
            if home.len() >= 4 {
                out = out.replace(&home, "~");
                let slashed = home.replace('\\', "/");
                if slashed != home {
                    out = out.replace(&slashed, "~");
                }
                let escaped = home.replace('\\', "\\\\");
                if escaped != home {
                    out = out.replace(&escaped, "~");
                }
            }
        }
    }
    out = redact_steam_ids(&out);
    out = redact_secret_values(&out);
    out
}

fn redact_steam_ids(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let digits = &input[start..i];
            let is_individual_id = digits.len() == 17
                && digits
                    .parse::<u64>()
                    .is_ok_and(|id| (0x0110_0001_0000_0000..=0x0110_0001_FFFF_FFFF).contains(&id));
            if is_individual_id {
                out.push_str("[steamid]");
            } else {
                out.push_str(digits);
            }
        } else {
            let Some(ch) = input[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn redact_secret_values(input: &str) -> String {
    const KEYS: &[&str] = &[
        "access_token",
        "refresh_token",
        "sessionid",
        "steamloginsecure",
        "password",
        "secret",
        "cookie",
        "authorization",
        "token",
    ];
    let mut lines = Vec::new();
    for line in input.lines() {
        let mut current = line.to_string();
        for key in KEYS {
            let mut search_from = 0;
            loop {
                let lower = current.to_ascii_lowercase();
                let Some(rel_pos) = lower[search_from..].find(key) else {
                    break;
                };
                let pos = search_from + rel_pos;
                let after = pos + key.len();
                let Some(sep_offset) = current[after..].find(['=', ':']) else {
                    search_from = after;
                    continue;
                };
                let prefix_end = after + sep_offset + 1;
                let tail = &current[prefix_end..];
                let trimmed = tail.trim_start();
                let ws_len = tail.len() - trimmed.len();
                let val_end = if *key == "authorization" {
                    trimmed.len()
                } else if let Some(quote) = trimmed.chars().next().filter(|c| *c == '"' || *c == '\'')
                {
                    trimmed[1..]
                        .find(quote)
                        .map(|close| close + 2)
                        .unwrap_or(trimmed.len())
                } else {
                    trimmed
                        .find(|c: char| matches!(c, ' ' | '\t' | ',' | ';' | '&' | ')' | '}' | ']'))
                        .unwrap_or(trimmed.len())
                };
                let kept_tail = &trimmed[val_end..];
                let replacement = format!("{}[redacted]", &tail[..ws_len]);
                current = format!("{}{}{}", &current[..prefix_end], replacement, kept_tail);
                // Advance using the replacement length because current changed size.
                search_from = (prefix_end + replacement.len()).min(current.len());
            }
        }
        lines.push(current);
    }
    lines.join("\n")
}

/// Returns a short environment header safe to include in public issues.
pub fn system_info() -> String {
    format!(
        "SteamOxide: v{}\nOS: {} ({})\nDebug build: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(debug_assertions),
    )
}

/// Builds the full markdown body shown in the preview modal and saved to disk.
pub fn report_markdown(error: &str, note: &str, logs: &str, dll_logs: &str) -> String {
    let mut out = String::new();
    out.push_str("### Summary\n");
    out.push_str(&scrub(error));
    if !note.trim().is_empty() {
        out.push_str("\n\n### Notes\n");
        out.push_str(&scrub(note.trim()));
    }
    out.push_str("\n\n### Environment\n```\n");
    out.push_str(&system_info());
    out.push_str("\n```\n");
    if !logs.trim().is_empty() {
        out.push_str("\n### Recent logs\n```\n");
        out.push_str(&scrub(logs.trim()));
        out.push_str("\n```\n");
    }
    if !dll_logs.trim().is_empty() {
        out.push_str("\n### steamclient DLL logs\n```\n");
        out.push_str(&scrub(dll_logs.trim()));
        out.push_str("\n```\n");
    }
    out
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Builds a pre-filled GitHub issue URL, truncating the body to stay within browser limits.
pub fn github_issue_url(title: &str, body: &str) -> String {
    let base = format!(
        "{REPO_ISSUES_URL}?labels=bug&title={}&body=",
        url_encode(title)
    );
    let encoded_body = url_encode(body);
    if base.len() + encoded_body.len() <= MAX_URL_BYTES {
        return format!("{base}{encoded_body}");
    }
    let notice = "\n\n...(truncated, full scrubbed report was copied to clipboard)";
    let budget = MAX_URL_BYTES.saturating_sub(base.len() + url_encode(notice).len());
    let mut short = String::new();
    let mut used = 0usize;
    for ch in body.chars() {
        let mut buf = [0u8; 4];
        let enc = url_encode(ch.encode_utf8(&mut buf));
        if used + enc.len() > budget {
            break;
        }
        short.push_str(&enc);
        used += enc.len();
    }
    format!("{base}{short}{}", url_encode(notice))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_steam_ids_secrets_and_home_path() {
        let home = std::env::var("HOME").ok();
        let raw = match &home {
            Some(h) if h.len() >= 4 => {
                format!("{h}/games user 76561198012345678 access_token=abcdef123456 cookie: foo=bar")
            }
            _ => "user 76561198012345678 access_token=abcdef123456 cookie: foo=bar".to_string(),
        };
        let clean = scrub(&raw);
        assert!(!clean.contains("76561198012345678"));
        assert!(clean.contains("[steamid]"));
        assert!(!clean.contains("abcdef123456"));
        assert!(!clean.contains("foo=bar"));
        assert!(clean.contains("access_token=[redacted]"));
        assert!(clean.contains("cookie: [redacted]"));
        if let Some(h) = &home {
            if h.len() >= 4 {
                assert!(!clean.contains(h));
                assert!(clean.contains("~/games"));
            }
        }
    }

    #[test]
    fn truncates_long_issue_urls_within_limit() {
        let long_body = "x".repeat(10_000);
        let url = github_issue_url("Crash report", &long_body);
        assert!(url.len() <= MAX_URL_BYTES + 16);
        assert!(url.starts_with(REPO_ISSUES_URL));
        assert!(url.contains("truncated"));
    }

    #[test]
    fn scrubs_multiple_tokens_auth_quotes_utf8_and_upper_steam_ids() {
        let multi = scrub("token=123456789012345678901234567890 token=LEAK");
        assert!(!multi.contains("LEAK"));
        assert_eq!(multi, "token=[redacted] token=[redacted]");

        let utf8 = scrub("token=123456789012 éé");
        assert_eq!(utf8, "token=[redacted] éé");

        let auth = scrub("authorization: Bearer example-secret");
        assert!(!auth.contains("example-secret"));
        assert_eq!(auth, "authorization: [redacted]");

        let quoted = scrub("password=\"two words\"");
        assert!(!quoted.contains("words"));
        assert_eq!(quoted, "password=[redacted]");

        let upper_id = scrub("player 76561200000000000");
        assert_eq!(upper_id, "player [steamid]");
    }

    #[test]
    fn read_log_tail_limits_read_to_final_64kib() {
        let path = std::env::temp_dir().join(format!(
            "steamoxide-tail-test-{}.log",
            std::process::id()
        ));
        let mut content = "A".repeat(MAX_STEAMCLIENT_BYTES + 1024);
        content.push_str("\nfinal-line\n");
        std::fs::write(&path, &content).unwrap();
        let tail = read_log_tail(&path);
        let _ = std::fs::remove_file(&path);
        assert!(tail.ends_with("final-line"));
        assert!(tail.len() <= MAX_STEAMCLIENT_BYTES);
    }

    #[test]
    fn report_markdown_includes_steamoxide_header_and_scrubbed_sections() {
        let md = report_markdown(
            "failed for 76561198012345678",
            "password=hunter2",
            "token=secretval",
            "cookie: sid=abc",
        );
        assert!(md.contains("SteamOxide: v"));
        assert!(md.contains("[steamid]"));
        assert!(md.contains("[redacted]"));
        assert!(!md.contains("76561198012345678"));
        assert!(!md.contains("hunter2"));
        assert!(!md.contains("secretval"));
        assert!(!md.contains("sid=abc"));
    }
}
