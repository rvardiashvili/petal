// Audit log — append-only record of all petal operations.
//
// Written to /var/log/petal/audit.log (system) with a fallback to
// ~/.local/share/petal/audit.log when the system path is not writable.
//
// Format (tab-separated):
//   <ISO-8601 timestamp>  <action>  <package>  <soil>  <user>  <note>

use std::path::PathBuf;

/// Append one entry to the audit log.
/// Silently ignores write failures — auditing must never break normal operation.
pub fn append(action: &str, package: &str, soil: &str, note: &str) {
    let line = format!(
        "{}\t{}\t{}\t{}\tuser:{}\t{}\n",
        iso_now(),
        action,
        package,
        soil,
        current_user(),
        note,
    );

    // Try system log path first; fall back to user-local.
    for path in [system_log_path(), user_log_path()] {
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() { continue; }
        }
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(line.as_bytes());
            return;
        }
    }
    // Both paths failed — print to stderr so nothing is silently lost.
    eprintln!("audit: {}", line.trim_end());
}

pub fn system_log_path() -> PathBuf {
    PathBuf::from("/var/log/petal/audit.log")
}

pub fn user_log_path() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(home).join(".local/share")
        });
    base.join("petal/audit.log")
}

fn iso_now() -> String {
    // No external crate — format manually from SystemTime.
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let (y, mo, d, h, mi, s) = epoch_to_parts(secs);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, mo, d, h, mi, s)
}

fn current_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

/// Decompose Unix epoch seconds into (year, month, day, hour, min, sec).
fn epoch_to_parts(mut s: u64) -> (u64, u64, u64, u64, u64, u64) {
    let sec  = s % 60; s /= 60;
    let min  = s % 60; s /= 60;
    let hour = s % 24; s /= 24;
    // Days since 1970-01-01.
    let mut days = s;
    let mut year = 1970u64;
    loop {
        let dy = if is_leap(year) { 366 } else { 365 };
        if days < dy { break; }
        days -= dy;
        year += 1;
    }
    let months = if is_leap(year) {
        [31,29,31,30,31,30,31,31,30,31,30,31]
    } else {
        [31,28,31,30,31,30,31,31,30,31,30,31]
    };
    let mut month = 1u64;
    for &dm in &months {
        if days < dm { break; }
        days -= dm;
        month += 1;
    }
    (year, month, days + 1, hour, min, sec)
}

fn is_leap(y: u64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

// ── Query support ────────────────────────────────────────────────────────────

/// A parsed audit log entry.
#[derive(Debug, Clone)]
pub struct Entry {
    pub timestamp: String,
    pub action:    String,
    pub package:   String,
    pub soil:      String,
    pub user:      String,
    pub note:      String,
}

/// Read and parse all audit log entries (system log first, then user log;
/// deduplicated by content since they may point to the same file).
pub fn read_all() -> Vec<Entry> {
    let mut lines_seen = std::collections::HashSet::new();
    let mut entries = Vec::new();

    for path in [system_log_path(), user_log_path()] {
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                if line.trim().is_empty() { continue; }
                if !lines_seen.insert(line.to_string()) { continue; }
                if let Some(e) = parse_entry(line) {
                    entries.push(e);
                }
            }
        }
    }
    entries
}

fn parse_entry(line: &str) -> Option<Entry> {
    let parts: Vec<&str> = line.splitn(6, '\t').collect();
    if parts.len() < 4 { return None; }
    Some(Entry {
        timestamp: parts[0].to_string(),
        action:    parts.get(1).unwrap_or(&"").to_string(),
        package:   parts.get(2).unwrap_or(&"").to_string(),
        soil:      parts.get(3).unwrap_or(&"").to_string(),
        user:      parts.get(4).unwrap_or(&"").to_string(),
        note:      parts.get(5).unwrap_or(&"").to_string(),
    })
}

/// Filter entries by optional criteria. All filters are case-insensitive
/// substring matches. `since` is an ISO-8601 prefix (e.g. "2026-04-16").
pub fn filter<'a>(
    entries: &'a [Entry],
    action:  Option<&str>,
    package: Option<&str>,
    soil:    Option<&str>,
    since:   Option<&str>,
    last_n:  Option<usize>,
) -> Vec<&'a Entry> {
    let mut result: Vec<&Entry> = entries.iter().filter(|e| {
        if let Some(a) = action {
            if !e.action.to_lowercase().contains(&a.to_lowercase()) { return false; }
        }
        if let Some(p) = package {
            if !e.package.to_lowercase().contains(&p.to_lowercase()) { return false; }
        }
        if let Some(s) = soil {
            if !e.soil.to_lowercase().contains(&s.to_lowercase()) { return false; }
        }
        if let Some(since) = since {
            if e.timestamp.as_str() < since { return false; }
        }
        true
    }).collect();

    if let Some(n) = last_n {
        let skip = result.len().saturating_sub(n);
        result = result.into_iter().skip(skip).collect();
    }

    result
}
