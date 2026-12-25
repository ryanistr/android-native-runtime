//! Android notifications surfaced in the launcher.
//!
//! The guest listener appends JSON lines to its files dir; that dir is owned by
//! Android uids, so the launcher reads it as root inside the guest namespaces.
use std::{
    collections::HashMap,
    process::Command,
};

const LOG_PATH: &str = "/data/data/com.anr.notifications/files/notifications.jsonl";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub package: String,
    pub title: String,
    pub text: String,
    pub progress: i32,
    pub progress_max: i32,
    pub ongoing: bool,
    pub post_time: i64,
}

/// Parses one listener log line; removed events return `None`.
pub fn parse_line(line: &str) -> Option<Notification> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if value.get("event")?.as_str()? != "posted" {
        return None;
    }
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Some(Notification {
        package: text("package"),
        title: text("title"),
        text: text("text"),
        progress: value
            .get("progress")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(-1) as i32,
        progress_max: value
            .get("progress_max")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(-1) as i32,
        ongoing: value
            .get("ongoing")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        post_time: value
            .get("post_time")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    })
}

/// Latest posted notification per package, newest first, capped at `limit`.
pub fn latest(text: &str, limit: usize) -> Vec<Notification> {
    let mut by_package: HashMap<String, Notification> = HashMap::new();
    for line in text.lines() {
        if let Some(notification) = parse_line(line) {
            let newer = by_package
                .get(&notification.package)
                .is_none_or(|old| notification.post_time >= old.post_time);
            if newer {
                by_package.insert(notification.package.clone(), notification);
            }
        }
    }
    let mut all: Vec<_> = by_package.into_values().collect();
    all.sort_by(|a, b| b.post_time.cmp(&a.post_time));
    all.truncate(limit);
    all
}

/// Reads the listener log from a running guest.
pub fn read_guest_log(init_pid: u32) -> Result<String, String> {
    let output = Command::new("timeout")
        .args(["5", "nsenter"])
        .args([
            "-t",
            &init_pid.to_string(),
            "-U",
            "-m",
            "-p",
            "-n",
            "-i",
            "-u",
            "--root",
            "--wd=/",
            "--",
            "/system/bin/cat",
            LOG_PATH,
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSTED: &str = r#"{"event":"posted","package":"com.android.vending","id":1,"tag":null,"key":"0|com.android.vending|1|null|10067","post_time":10,"ongoing":true,"title":"Downloading","text":"42%","progress":42,"progress_max":100,"progress_indeterminate":false}"#;

    #[test]
    fn parses_posted_lines_and_ignores_removed_ones() {
        let notification = parse_line(POSTED).unwrap();
        assert_eq!(notification.package, "com.android.vending");
        assert_eq!(notification.title, "Downloading");
        assert_eq!(notification.progress, 42);
        assert!(notification.ongoing);
        assert_eq!(
            parse_line(r#"{"event":"removed","package":"com.android.vending","post_time":11}"#),
            None
        );
        assert_eq!(parse_line("not json"), None);
    }

    #[test]
    fn keeps_the_newest_notification_per_package() {
        let older = POSTED.replace("\"post_time\":10", "\"post_time\":5").replace("42%", "10%");
        let other = r#"{"event":"posted","package":"com.android.shell","post_time":7,"title":"Shell","text":""}"#;
        let text = format!("{older}\n{POSTED}\n{other}\n");
        let recent = latest(&text, 5);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].package, "com.android.vending");
        assert_eq!(recent[0].text, "42%");
        assert_eq!(recent[1].package, "com.android.shell");
        assert_eq!(latest(&text, 1).len(), 1);
    }
}
