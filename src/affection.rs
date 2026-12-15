//! Local, deterministic pacing for optional companionship.
//! No model request is needed to decide whether to interrupt.

pub fn resets_contact(kind: &str) -> bool {
    matches!(kind, "greeting" | "anniversary" | "night" | "affection" | "chat")
}

#[derive(Default)]
pub struct History {
    pub contact: Option<i64>,
    pub notice: Option<i64>,
    pub paused_until: i64,
    pub count: usize,
    pub night: bool,
}

pub fn restore(rows: &[serde_json::Value], now: chrono::DateTime<chrono::Local>) -> History {
    let mut history = History::default();
    for row in rows.iter().rev() {
        let Some(kind) = row["kind"].as_str() else { continue };
        if !matches!(kind, "companion-contact" | "feedback" | "decision") { continue; }
        let Some(text) = row["text"].as_str() else { continue };
        let Some(time) = row["time"].as_str().and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok()) else { continue };
        let stamp = time.timestamp();
        if stamp > now.timestamp() { continue; }
        match (kind, text) {
            ("feedback", "affection:11") => history.paused_until = history.paused_until.max(stamp + 3600),
            ("decision", "affection:model-skip") => history.paused_until = history.paused_until.max(stamp + 900),
            ("decision", "affection:model-defer") => history.paused_until = history.paused_until.max(stamp + 120),
            ("companion-contact", event) => {
                if event != "chat" { history.notice.get_or_insert(stamp); }
                if resets_contact(event) { history.contact.get_or_insert(stamp); }
                if time.with_timezone(&chrono::Local).date_naive() == now.date_naive() {
                    if event == "affection" { history.count += 1; }
                    if event == "night" { history.night = true; }
                }
            }
            _ => {}
        }
    }
    history
}

pub struct Moment<'a> {
    pub active: bool,
    pub companion_mode: bool,
    pub quiet: bool,
    pub resting: bool,
    pub focused_seconds: u64,
    pub since_contact: u64,
    pub since_notice: u64,
    pub interval_seconds: u64,
    pub sent_today: usize,
    pub daily_limit: usize,
    pub dismissals: usize,
    pub hour: u32,
    pub name: &'a str,
}

impl Moment<'_> {
    pub fn due(&self) -> bool {
        self.companion_mode && self.sent_today < self.daily_limit && self.since_contact >= self.interval_seconds
    }

    pub fn wait(&self) -> u64 {
        let focus_delay = if self.focused_seconds >= 1500 { 600 } else { 0 };
        (self.interval_seconds + focus_delay).saturating_sub(self.since_contact)
            .max(300u64.saturating_sub(self.since_notice))
    }

    pub fn reason(&self) -> &'static str {
        if !self.companion_mode { "disabled" }
        else if self.sent_today >= self.daily_limit { "daily-limit" }
        else if self.quiet { "quiet-hours" }
        else if !self.active { "inactive" }
        else if self.resting { "rest" }
        else if self.dismissals >= 3 { "dismissals" }
        else if !self.due() { "interval" }
        else if self.since_notice < 300 { "notice-gap" }
        else if self.wait() > 0 { "focus" }
        else { "ready" }
    }
}

pub fn invitation(moment: &Moment<'_>) -> String {
    let lines = match moment.hour {
        0..=6 | 22..=23 => [
            "夜已经很安静了。手上的事告一段落，就给自己留一点休息的时间吧。",
            "晚一点再继续也可以。今晚不用把所有事情都做完。",
            "陪你把今天慢慢收好。还有想说的话，我听着。",
        ],
        7..=11 => [
            "想轻轻和你打个招呼。今天从一件小事开始就好，我陪你。",
            "不用急着进入状态。喝口水，按自己的节奏开始今天吧。",
            "今天也留一点时间给喜欢的东西吧。想说话的时候，我在。",
        ],
        12..=17 => [
            "过来轻轻陪你一下。手边放杯水吧，不用回复我。",
            "想提醒你，也给自己留一点舒服的时间。看看窗外，松一松肩膀。",
            "不一定要有什么进展才值得被关心。想聊聊，或者安静待着，都可以。",
        ],
        _ => [
            "到傍晚了。记得给自己留一顿好好吃饭的时间。",
            "今天有什么小事让你开心吗？想分享的时候，我很愿意听。",
            "来陪你待一会儿。今天没做完的事，也可以留给明天。",
        ],
    };
    format!("{}，{}", moment.name, lines[moment.sent_today % lines.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moment() -> Moment<'static> {
        Moment { active: true, companion_mode: true, quiet: false, resting: false,
            focused_seconds: 60, since_contact: 2700, since_notice: 2700, interval_seconds: 2700,
            sent_today: 0, daily_limit: 4, dismissals: 0, hour: 15, name: "Juve" }
    }

    #[test]
    fn return_and_review_keep_the_same_due_invitation() {
        let mut state = moment();
        state.since_contact = 55 * 60;
        for (event, elapsed) in [("return", 20), ("review", 299)] {
            assert!(!resets_contact(event));
            state.since_notice = elapsed;
            assert!(state.due());
            assert_eq!(state.reason(), "notice-gap");
        }
        state.since_notice = 300;
        assert_eq!(state.reason(), "ready");
        state.since_contact = 0;
        assert!(!state.due());
    }

    #[test]
    fn prolonged_focus_delays_but_does_not_cancel_care() {
        let mut state = moment();
        state.focused_seconds = 3300;
        assert!(state.due());
        assert_eq!(state.wait(), 600);
        state.since_contact += 600;
        assert_eq!(state.reason(), "ready");
        state.quiet = true;
        assert_eq!(state.reason(), "quiet-hours");
    }

    #[test]
    fn restart_preserves_contact_gap_count_and_snooze() {
        let now = chrono::Local::now();
        let rows = [
            serde_json::json!({"kind":"companion-contact","text":"affection","time":now.to_rfc3339()}),
            serde_json::json!({"kind":"feedback","text":"affection:11","time":now.to_rfc3339()}),
        ];
        let history = restore(&rows, now);
        assert_eq!(history.contact, Some(now.timestamp()));
        assert_eq!(history.notice, history.contact);
        assert_eq!(history.count, 1);
        assert_eq!(history.paused_until, now.timestamp() + 3600);
    }

    #[test]
    fn continuous_work_allows_care_after_a_break_without_stacking_popups() {
        let mut state = moment();
        let mut contact = 0;
        let mut notice = 0;
        for (minute, kind) in [(0, "greeting"), (31, "heat"), (38, "recovery"), (60, "break")] {
            notice = minute * 60;
            if resets_contact(kind) { contact = notice; }
        }
        for elapsed in [299, 300] {
            state.since_notice = elapsed;
            state.since_contact = notice + elapsed - contact;
            state.focused_seconds = elapsed;
            assert_eq!(state.reason() == "ready", elapsed == 300);
        }
        assert!(resets_contact("affection"));
        assert!(!resets_contact("return"));
    }

    #[test]
    fn warm_invitation_uses_name_and_varies() {
        let mut m = moment();
        let first = invitation(&m);
        assert!(first.starts_with("Juve，"));
        m.sent_today = 1;
        assert_ne!(invitation(&m), first);
    }

    #[test]
    fn respects_each_interruption_boundary() {
        for boundary in 0..9 {
            let mut m = moment();
            match boundary {
                0 => m.active = false,
                1 => m.companion_mode = false,
                2 => m.quiet = true,
                3 => m.resting = true,
                4 => m.focused_seconds = 1500,
                5 => m.since_contact = 2699,
                6 => m.sent_today = 4,
                7 => m.dismissals = 3,
                _ => m.daily_limit = 0,
            }
            assert_ne!(m.reason(), "ready", "boundary {boundary}");
        }
    }

    #[test]
    fn every_hour_has_a_message() {
        for hour in 0..24 {
            let mut m = moment();
            m.hour = hour;
            assert!(!invitation(&m).is_empty());
        }
    }
}
