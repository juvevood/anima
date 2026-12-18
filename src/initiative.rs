use chrono::{DateTime, Local};
use serde_json::Value;
use std::collections::HashSet;

pub fn enabled(key: &str) -> bool {
    crate::cognition::config_section("persona").and_then(|settings| settings[key].as_bool())
        .unwrap_or_else(|| crate::cognition::interaction_mode() == "companion")
}

pub fn task_name(command: &str) -> String {
    if enabled("project_context") {
        if let Ok(path) = std::env::current_dir() {
            if let Some(name) = path.file_name() {
                return format!("{} · {command}", name.to_string_lossy());
            }
        }
    }
    command.to_owned()
}

fn category(window: &Value) -> Option<&'static str> {
    let app = ["app_id", "class", "initialClass", "class_name"].iter()
        .find_map(|key| window[*key].as_str())?.to_lowercase();
    for (category, names) in [
        ("编辑器", &["zed", "code", "idea", "vim", "emacs"][..]),
        ("终端", &["kitty", "wezterm", "alacritty", "ghostty", "terminal", "foot"]),
        ("浏览器", &["firefox", "chrome", "chromium", "brave"]),
        ("沟通", &["slack", "telegram", "discord", "wechat"]),
    ] {
        if names.iter().any(|name| app.contains(name)) { return Some(category); }
    }
    None
}

pub fn sample() {
    if enabled("observe_apps") {
        if let Some(app) = crate::actions::current_window().as_ref().and_then(category) {
            crate::monitor::remember("app-sample", app);
        }
    }
}

pub fn consolidate(now: DateTime<Local>) {
    if !enabled("daily_memory") { return; }
    let entries = crate::monitor::memories();
    for days in (1..=7).rev() {
        let date = (now.date_naive() - chrono::Duration::days(days)).to_string();
        if entries.iter().any(|entry| entry["kind"] == "day-summary"
            && entry["text"].as_str().is_some_and(|text| text.starts_with(&date))) { continue; }
        let mut seconds = 0u64;
        let mut done = 0;
        let mut failed = 0;
        let mut chats = 0;
        for entry in entries.iter().filter(|row| row["time"].as_str().is_some_and(|time| time.starts_with(&date))) {
            match entry["kind"].as_str() {
                Some("focus") => seconds += entry["text"].as_str().and_then(|text| text.parse::<u64>().ok()).unwrap_or(0).min(60),
                Some("done") => done += 1,
                Some("failed") => failed += 1,
                Some("companion-contact") if entry["text"] == "chat" => chats += 1,
                _ => {}
            }
        }
        if seconds > 0 || done + failed + chats > 0 {
            crate::monitor::remember("day-summary", &format!("{date} · 活跃 {} 分钟 · 成功 {done} 次 · 失败 {failed} 次 · 对话 {chats} 次", seconds / 60));
        }
    }
}

#[derive(Clone, Debug)]
pub struct Topic {
    pub key: String,
    pub question: String,
    pub detail: String,
    pub source: &'static str,
}

impl Topic {
    pub fn shared(&self, memory: bool, system: bool) -> Option<String> {
        match self.source {
            "goal" if memory => Some(self.detail.clone()),
            "task" if system && memory => Some(self.detail.clone()),
            "task" | "focus" | "activity" if system => Some(self.question.clone()),
            _ => None,
        }
    }
}

fn label(text: &str) -> &str {
    text.rsplit_once(" · 耗时 ")
        .filter(|(_, elapsed)| elapsed.strip_suffix(" 秒").is_some_and(|n| n.parse::<u64>().is_ok()))
        .map_or(text, |(name, _)| name).trim()
}

pub fn current(requested: Option<&str>) -> Option<Topic> {
    ranked(requested).into_iter().next()
}

pub fn ranked(requested: Option<&str>) -> Vec<Topic> {
    let records = crate::memory::list().unwrap_or_default();
    let now = Local::now();
    let mut topics = candidates(&records, now, requested);
    if !enabled("observe_apps") { topics.retain(|topic| topic.source != "activity"); }
    if crate::cognition::learning_enabled() {
        topics.sort_by_key(|topic| -score(&records, now, topic.source));
    }
    topics
}

fn score(records: &[(String, Value)], now: DateTime<Local>, source: &str) -> i32 {
    records.iter().rev().filter_map(|(_, entry)| {
        if entry["kind"] != "topic-feedback" { return None; }
        let (category, action) = entry["text"].as_str()?.split_once(':')?;
        let time = DateTime::parse_from_rfc3339(entry["time"].as_str()?).ok()?;
        if category != source || !(0..14).contains(&now.signed_duration_since(time).num_days()) { return None; }
        match action { "10" => Some(1), "11" | "2" => Some(-1), _ => None }
    }).take(6).sum()
}

pub fn pacing(entries: &[Value]) -> u64 {
    let since = Local::now() - chrono::Duration::days(7);
    let balance: i32 = entries.iter().rev().filter_map(|entry| {
        if entry["kind"] != "feedback" || DateTime::parse_from_rfc3339(entry["time"].as_str()?).ok()? < since { return None; }
        match entry["text"].as_str()? {
            "affection:2" | "affection:11" => Some(1),
            "affection:10" => Some(-1),
            _ => None,
        }
    }).take(6).sum();
    balance.clamp(0, 3) as u64 * 600
}

#[cfg(test)]
fn select(records: &[(String, Value)], now: DateTime<Local>, requested: Option<&str>) -> Option<Topic> {
    candidates(records, now, requested).into_iter().next()
}

fn candidates(records: &[(String, Value)], now: DateTime<Local>, requested: Option<&str>) -> Vec<Topic> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut goals = Vec::new();
    let mut apps = Vec::new();
    let mut yesterday = None;
    let mut resolved = HashSet::new();
    let mut tasks = Vec::new();
    let mut focus = 0u64;
    for (id, entry) in records.iter().rev() {
        let Some(time) = entry["time"].as_str().and_then(|value| DateTime::parse_from_rfc3339(value).ok()) else { continue };
        let age = now.signed_duration_since(time).num_seconds();
        let Some(text) = entry["text"].as_str().map(str::trim).filter(|text| !text.is_empty()) else { continue };
        if age < 0 { continue; }
        let today = time.with_timezone(&Local).date_naive() == now.date_naive();
        match entry["kind"].as_str() {
            Some("initiative") if today => { seen.insert(text); }
            Some("goal") if entry["status"] != "done" && age >= 3600 => {
                goals.push((id, text));
            }
            Some("app-sample") if age < 1800 && matches!(text, "编辑器" | "浏览器" | "终端" | "沟通") => apps.push(text),
            Some("focus") if today => focus += text.parse::<u64>().unwrap_or(0).min(60),
            Some(kind @ ("failed" | "done" | "task-started")) if age <= 172800 => {
                let name = label(text);
                let newest = resolved.insert(name);
                if age <= 7200 {
                    tasks.push((id, kind, name, age));
                } else if newest && kind == "failed" && yesterday.is_none()
                    && time.with_timezone(&Local).date_naive().succ_opt() == Some(now.date_naive()) {
                    yesterday = Some((id, name));
                }
            }
            _ => {}
        }
    }
    let wanted = |key: &str| requested.map_or_else(|| !seen.contains(key), |id| key == id);
    if let Some(&(id, kind, name, age)) = tasks.first() {
        let key = format!("task-{id}");
        if kind != "task-started" && age >= 300 && wanted(&key) {
            let failures = tasks.iter().skip(1)
                .filter(|(_, outcome, task, _)| *task == name && *outcome != "task-started")
                .take_while(|(_, outcome, _, _)| *outcome == "failed").count();
            let question = match (kind, failures) {
                ("done", 0) => "最近有一项任务完成了。要不要一起记下接下来的一步？".to_owned(),
                ("done", count) => format!("同名任务前面失败了 {count} 次，这次成功了。想记下这次改了什么吗？"),
                (_, 0) => "最近一项任务没有成功。要一起看看最后一条错误吗？".to_owned(),
                (_, count) => format!("同名任务连续失败了 {} 次。要不要一起对比最近两次的错误？", count + 1),
            };
            let detail = format!("「{}」{question}", name.chars().take(100).collect::<String>());
            result.push(Topic { key, question, detail, source: "task" });
        }
    }
    if let Some((id, name)) = yesterday {
        let key = format!("retry-{id}");
        if wanted(&key) {
            result.push(Topic { key, source: "task",
                question: "昨天有项任务没通过，我还没看到新的结果。今天要接着看吗？".into(),
                detail: format!("昨天「{}」没有通过。后来解决了吗？", name.chars().take(100).collect::<String>()) });
        }
    }
    for (id, text) in goals.into_iter().rev() {
        let key = format!("goal-{id}");
        if wanted(&key) {
            result.push(Topic {
                key, source: "goal",
                question: "你留了一个还没标记完成的目标。要一起挑个小步骤吗？".into(),
                detail: format!("你记下的目标是「{}」。现在进展到哪一步了？", text.chars().take(120).collect::<String>()),
            });
            if result.len() >= 5 { break; }
        }
    }
    let switches = apps.windows(2).filter(|pair| pair[0] != pair[1]).count();
    let key = format!("activity-{}", now.date_naive());
    if switches >= 5 && wanted(&key) {
        let question = "最近半小时在几类应用之间切换了好几次。想把手头的事整理成一个小清单吗？".to_owned();
        result.push(Topic { key, detail: question.clone(), question, source: "activity" });
    }
    let key = format!("focus-{}", now.date_naive());
    if focus >= 3600 && wanted(&key) {
        let question = format!("今天桌面累计活跃约 {} 分钟了。有没有一件事，你想留给明天接着做？", focus / 60);
        result.push(Topic { key, detail: question.clone(), question, source: "focus" });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use serde_json::json;

    fn record(now: DateTime<Local>, age: i64, kind: &str, text: &str) -> (String, Value) {
        (age.to_string(), json!({"time":(now - Duration::seconds(age)).to_rfc3339(), "kind":kind, "text":text}))
    }

    #[test]
    fn carry_over_only_until_a_new_result_arrives() {
        let now = Local::now();
        let mut rows = vec![record(now, 86400, "failed", "project · test")];
        assert!(select(&rows, now, None).unwrap().question.contains("昨天"));
        rows.push(record(now, 10, "done", "project · test"));
        assert!(select(&rows, now, None).is_none());
    }

    #[test]
    fn app_samples_and_explicit_feedback() {
        let now = Local::now();
        let mut rows = Vec::new();
        for index in 0..6 {
            let app = if index % 2 == 0 { "kitty" } else { "dev.zed.Zed" };
            let category = category(&json!({"app_id":app,"title":"private"})).unwrap();
            rows.push(record(now, (6-index)*60, "app-sample", category));
        }
        assert_eq!(select(&rows, now, None).unwrap().source, "activity");
        rows.push(record(now, 10, "topic-feedback", "activity:11"));
        assert_eq!(score(&rows, now, "activity"), -1);
        assert_eq!(pacing(&[record(now, 20, "feedback", "affection:0").1]), 0);
        assert_eq!(pacing(&[record(now, 20, "feedback", "affection:11").1]), 600);
    }

    #[test]
    fn latest_result_replaces_failures_and_new_work_cancels_followup() {
        let now = Local::now();
        let mut rows = vec![
            record(now, 8100, "failed", "test"),
            record(now, 900, "failed", "test · 耗时 8 秒"),
            record(now, 850, "done", "other"),
            record(now, 800, "failed", "test · 耗时 1 秒"),
        ];
        assert!(select(&rows, now, None).unwrap().question.contains("连续失败了 2 次"));
        rows.push(record(now, 600, "done", "test · 耗时 7 秒"));
        let topic = select(&rows, now, None).unwrap();
        assert!(topic.question.contains("2 次，这次成功"));
        assert!(!topic.question.contains("test"));
        assert!(topic.shared(true, false).is_none());
        assert!(!topic.shared(false, true).unwrap().contains("test"));
        assert!(topic.shared(true, true).unwrap().contains("test"));
        rows.push(record(now, 0, "initiative", &topic.key));
        assert!(select(&rows, now, None).is_none());
        assert!(select(&rows, now, Some(&topic.key)).is_some());
        rows.push(record(now, 0, "task-started", "test"));
        assert!(select(&rows, now, Some(&topic.key)).is_none());
    }

    #[test]
    fn goals_respect_sharing_completion_and_daily_memory() {
        let now = Local::now();
        let mut rows = vec![record(now, 90000, "goal", "private")];
        let topic = select(&rows, now, None).unwrap();
        assert!(!topic.question.contains("private"));
        assert!(topic.shared(false, true).is_none());
        assert!(topic.shared(true, false).unwrap().contains("private"));
        rows.push(record(now, 0, "initiative", &topic.key));
        assert!(select(&rows, now, None).is_none());
        assert!(select(&rows, now + Duration::hours(25), None).is_some());
        rows[0].1["status"] = json!("done");
        assert!(select(&rows, now, Some(&topic.key)).is_none());
    }

    #[test]
    fn focus_uses_only_today_and_ignores_stale_or_future_results() {
        use chrono::Timelike;
        let now = Local::now().with_hour(12).unwrap().with_minute(0).unwrap().with_second(0).unwrap();
        let mut rows = vec![record(now, 7300, "failed", "old"), record(now, -60, "done", "future"),
            record(now, 90000, "focus", "60")];
        rows.extend((0..59).map(|_| record(now, 0, "focus", "60")));
        assert!(select(&rows, now, None).is_none());
        rows.push(record(now, 0, "focus", "60"));
        let topic = select(&rows, now, None).unwrap();
        assert!(topic.question.contains("60 分钟"));
        assert!(topic.shared(true, false).is_none());
    }
}
