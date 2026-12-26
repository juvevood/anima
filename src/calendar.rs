use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime};
use serde_json::Value;
use std::{fs, path::PathBuf};

#[derive(Debug, Clone)]
pub struct Event {
    pub start: Option<NaiveDateTime>,
    pub all_day: bool,
    pub summary: String,
}

fn calendar_paths() -> Vec<PathBuf> {
    let config = crate::cognition::config_section("calendar").unwrap_or(Value::Null);
    if config["enabled"].as_bool() == Some(false) { return Vec::new(); }
    if let Some(path) = config["path"].as_str().filter(|path| !path.trim().is_empty()) {
        let path = if let Some(relative) = path.strip_prefix("~/") {
            std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(relative)
        } else { PathBuf::from(path) };
        return vec![path];
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let root = home.join(".local/share/evolution/calendar");
    let mut paths = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() { dirs.push(path); }
            else if path.extension().is_some_and(|extension| extension == "ics") { paths.push(path); }
        }
    }
    paths.sort();
    paths
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push(' '),
                Some('\\') => out.push('\\'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some(other) => out.push(other),
                None => {}
            }
        } else { out.push(ch); }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_start(property: &str, value: &str) -> (Option<NaiveDateTime>, bool) {
    if value.len() == 8 {
        return (NaiveDate::parse_from_str(value, "%Y%m%d").ok().and_then(|date| date.and_hms_opt(0, 0, 0)), true);
    }
    let value = value.trim_end_matches('Z');
    let parsed = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S")
        .or_else(|_| NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M" )).ok();
    let Some(parsed) = parsed else { return (None, false) };
    if property.contains('Z') {
        let utc = DateTime::<chrono::Utc>::from_naive_utc_and_offset(parsed, chrono::Utc);
        (Some(utc.with_timezone(&Local).naive_local()), false)
    } else { (Some(parsed), false) }
}

fn recurring_on(rule: &str, start: NaiveDate, today: NaiveDate) -> bool {
    if today < start { return false; }
    let parts = rule.split(';').filter_map(|item| item.split_once('=')).collect::<std::collections::HashMap<_, _>>();
    let interval = parts.get("INTERVAL").and_then(|value| value.parse::<i64>().ok()).unwrap_or(1).max(1);
    match parts.get("FREQ").copied() {
        Some("DAILY") => (today - start).num_days() % interval == 0,
        Some("WEEKLY") => {
            let byday = parts.get("BYDAY").map(|value| value.split(',').collect::<Vec<_>>());
            let weekday = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"][today.weekday().num_days_from_monday() as usize];
            let weeks = ((today - start).num_days() + start.weekday().num_days_from_monday() as i64) / 7;
            weeks % interval == 0 && byday.as_ref().map_or(today.weekday() == start.weekday(), |days| days.contains(&weekday))
        }
        Some("MONTHLY") => {
            let months = (today.year() - start.year()) as i64 * 12 + today.month() as i64 - start.month() as i64;
            months >= 0 && months % interval == 0 && today.day() == start.day()
        }
        Some("YEARLY") => (today.year() - start.year()) as i64 % interval == 0
            && today.month() == start.month() && today.day() == start.day(),
        _ => false,
    }
}

fn parse_ics(contents: &str, today: NaiveDate) -> Vec<Event> {
    let mut unfolded = Vec::<String>::new();
    for line in contents.lines() {
        let line = line.trim_end_matches('\r');
        if (line.starts_with(' ') || line.starts_with('\t')) && !unfolded.is_empty() {
            unfolded.last_mut().unwrap().push_str(line.trim_start());
        } else { unfolded.push(line.to_owned()); }
    }
    let mut events = Vec::new();
    let mut in_event = false;
    let mut start: Option<NaiveDateTime> = None;
    let mut all_day = false;
    let mut end: Option<NaiveDateTime> = None;
    let mut summary = String::new();
    let mut status = String::new();
    let mut rrule = String::new();
    for line in unfolded {
        if line == "BEGIN:VEVENT" {
            in_event = true; start = None; end = None; all_day = false; summary.clear(); status.clear(); rrule.clear();
        } else if line == "END:VEVENT" && in_event {
            if !summary.is_empty() && status != "CANCELLED" {
                let occurs_today = match (start, end) {
                    (Some(from), Some(until)) if all_day => {
                        (from.date() <= today && until.date() > today)
                            || recurring_on(&rrule, from.date(), today)
                    }
                    (Some(from), Some(until)) => {
                        (from.date() <= today && until.date() >= today && until > from)
                            || (recurring_on(&rrule, from.date(), today) && until > from)
                    }
                    (Some(from), None) => from.date() == today || recurring_on(&rrule, from.date(), today),
                    _ => false,
                };
                if occurs_today { events.push(Event { start, all_day, summary: summary.clone() }); }
            }
            in_event = false;
        } else if in_event {
            let Some((key, value)) = line.split_once(':') else { continue };
            let prop = key.split(';').next().unwrap_or(key);
            match prop {
                "DTSTART" => { let (parsed, day) = parse_start(key, value); start = parsed; all_day = day; }
                "DTEND" => end = parse_start(key, value).0,
                "SUMMARY" => summary = unescape(value).chars().take(160).collect(),
                "STATUS" => status = value.to_owned(),
                "RRULE" => rrule = value.to_owned(),
                _ => {}
            }
        }
    }
    events.sort_by_key(|event| event.start);
    events.truncate(8);
    events
}

pub fn today(date: NaiveDate) -> Vec<Event> {
    let mut events = calendar_paths().into_iter().flat_map(|path| {
        fs::read_to_string(path).map(|contents| parse_ics(&contents, date)).unwrap_or_default()
    }).collect::<Vec<_>>();
    events.sort_by_key(|event| event.start);
    events.truncate(8);
    events
}

pub fn greeting(events: &[Event]) -> String {
    if events.is_empty() { return "今天暂时没有安排。愿你按自己的节奏开始新的一天，记得给自己留一点从容。".into(); }
    let agenda = events.iter().map(|event| {
        let time = if event.all_day { "全天".to_owned() }
            else { event.start.map(|start| start.format("%H:%M").to_string()).unwrap_or_default() };
        format!("{time} {}", event.summary)
    }).collect::<Vec<_>>().join("；");
    format!("今天的日程有：{agenda}。请结合这些真实安排，写一句简短温馨的中文开场，语气体贴自然，提醒用户从容开始，不增添日历里没有的信息。")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_only_today_events_and_unfolds_summary() {
        let input = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261226T093000\nDTEND:20261226T103000\nSUMMARY:和团队\n 一起讨论\nEND:VEVENT\nBEGIN:VEVENT\nDTSTART;VALUE=DATE:20261227\nDTEND;VALUE=DATE:20261228\nSUMMARY:明天\nEND:VEVENT\nEND:VCALENDAR";
        let rows = parse_ics(input, "2026-12-26".parse().unwrap());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].summary, "和团队一起讨论");
        assert!(greeting(&rows).contains("09:30 和团队一起讨论"));
    }

    #[test]
    fn includes_weekly_recurring_events_on_matching_weekday() {
        let input = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nDTSTART:20261219T093000\nDTEND:20261219T103000\nRRULE:FREQ=WEEKLY;BYDAY=SA\nSUMMARY:每周碰面\nEND:VEVENT\nEND:VCALENDAR";
        let rows = parse_ics(input, "2026-12-26".parse().unwrap());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].summary, "每周碰面");
    }
}
