//! In-memory ring buffer of tracing events for the `.logs` command.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::Level;

const MAX_ENTRIES: usize = 5000;

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub timestamp: SystemTime,
    pub level: String,
    pub weight: u8,
    pub target: String,
    pub file: String,
    pub line: u32,
    pub message: String,
}

impl LogEntry {
    pub fn weight(&self) -> u8 {
        self.weight
    }

    /// Formats the entry grouped by `(time, level)`: the header `18:23:59 DEBUG` is emitted
    /// once per group, followed by message lines without repeating the time and level.
    pub fn format_grouped(&self, last_group: &mut Option<(String, String)>) -> String {
        let timestamp = format_timestamp(self.timestamp);
        let time = timestamp.get(11..).unwrap_or(&timestamp).to_string();
        let key = (time.clone(), self.level.clone());
        let mut out = String::new();
        if last_group.as_ref() != Some(&key) {
            if last_group.is_some() {
                out.push('\n');
            }
            out.push_str(&format!("{time} {}\n", self.level));
            *last_group = Some(key);
        }
        out.push_str(&self.message);
        out.push('\n');
        out
    }
}

fn buffer() -> &'static Mutex<VecDeque<LogEntry>> {
    static BUFFER: OnceLock<Mutex<VecDeque<LogEntry>>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub fn level_weight(level: &str) -> u8 {
    match level.to_ascii_uppercase().as_str() {
        "CRITICAL" => 50,
        "ERROR" => 50,
        "WARN" | "WARNING" => 30,
        "INFO" => 20,
        "DEBUG" => 10,
        "TRACE" => 5,
        _ => 20,
    }
}

fn is_noisy_target(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    [
        "grammers",
        "hyper",
        "h2",
        "reqwest",
        "rustls",
        "tokio",
        "tower",
        "trust_dns",
        "mio",
        "socket2",
        "want",
        "http",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

pub fn push(level: Level, target: &str, file: &str, line: u32, message: String) {
    let weight = level_weight(level.as_str());
    if is_noisy_target(target) && weight < 30 {
        return;
    }
    if weight < 20 && message.trim_start().starts_with("selftest") {
        return;
    }
    let entry = LogEntry {
        timestamp: SystemTime::now(),
        level: level.as_str().to_string(),
        weight,
        target: target.to_string(),
        file: file.to_string(),
        line,
        message,
    };
    if let Ok(mut guard) = buffer().lock() {
        if guard.len() >= MAX_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(entry);
    }
}

pub fn snapshot() -> Vec<LogEntry> {
    buffer()
        .lock()
        .map(|guard| guard.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn clear() {
    if let Ok(mut guard) = buffer().lock() {
        guard.clear();
    }
}

pub fn format_timestamp(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let seconds_of_day = secs.rem_euclid(86_400);
    let hours = seconds_of_day / 3600;
    let minutes = (seconds_of_day % 3600) / 60;
    let seconds = seconds_of_day % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hours:02}:{minutes:02}:{seconds:02}")
}
