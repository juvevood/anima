//! Local, deterministic pacing for optional companionship.
//! No model request is needed to decide whether to interrupt.

pub fn resets_contact(kind: &str) -> bool {
    matches!(kind, "greeting" | "return" | "anniversary" | "night" | "affection" | "chat")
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

pub fn eligible(moment: &Moment<'_>) -> bool {
    moment.active && moment.companion_mode && !moment.quiet && !moment.resting
        && moment.focused_seconds < 1500 && moment.since_contact >= moment.interval_seconds
        && moment.since_notice >= 300 && moment.sent_today < moment.daily_limit && moment.dismissals < 3
}

pub fn invitation(moment: &Moment<'_>) -> Option<String> {
    if !eligible(moment) { return None; }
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
    Some(format!("{}，{}", moment.name, lines[moment.sent_today % lines.len()]))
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
            assert_eq!(eligible(&state), elapsed == 300);
        }
        assert!(resets_contact("affection") && resets_contact("return"));
    }

    #[test]
    fn warm_invitation_uses_name_and_varies() {
        let mut m = moment();
        let first = invitation(&m).unwrap();
        assert!(first.starts_with("Juve，"));
        m.sent_today = 1;
        assert_ne!(invitation(&m).unwrap(), first);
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
            assert!(invitation(&m).is_none(), "boundary {boundary}");
        }
    }

    #[test]
    fn every_hour_has_a_message() {
        for hour in 0..24 {
            let mut m = moment();
            m.hour = hour;
            assert!(!invitation(&m).unwrap().is_empty());
        }
    }
}
