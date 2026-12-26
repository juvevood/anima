use chrono::{Local, Timelike};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque, HashSet},
    fs::{self},
    io::{self, Write},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Components, Disks, ProcessRefreshKind, ProcessesToUpdate, System};

pub fn state_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .ok_or_else(|| io::Error::other("Missing home directory"))?;
    let path = base.join("anima");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&path)?;
    Ok(path)
}

pub fn remember(kind: &str, text: &str) {
    if let Err(error) = crate::memory::append(kind, text) { eprintln!("Anima memory: {error}"); }
}

pub fn memories() -> Vec<Value> {
    state_dir().ok().and_then(|dir| fs::read_to_string(dir.join("memory.jsonl")).ok())
        .unwrap_or_default().lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

pub fn review() -> String {
    review_day(Local::now().date_naive())
}

fn review_day(date: chrono::NaiveDate) -> String {
    let today = date.format("%Y-%m-%d").to_string();
    let entries = memories();
    let tasks: Vec<_> = entries.iter().filter(|entry| entry["kind"] == "done"
        && entry["time"].as_str().is_some_and(|time| time.starts_with(&today)))
        .filter_map(|entry| entry["text"].as_str()).collect();
    let failed: Vec<_> = entries.iter().filter(|entry| entry["kind"] == "failed"
        && entry["time"].as_str().is_some_and(|time| time.starts_with(&today)))
        .filter_map(|entry| entry["text"].as_str()).collect();
    let focus: u64 = entries.iter().filter(|entry| entry["kind"] == "focus"
        && entry["time"].as_str().is_some_and(|time| time.starts_with(&today)))
        .filter_map(|entry| entry["text"].as_str().and_then(|text| text.parse::<u64>().ok())).sum();
    if tasks.is_empty() && failed.is_empty() && focus == 0 {
        "这一天还没有记录完成事项。".into()
    } else {
        let mut lines = vec![format!("今天陪你专注了约 {} 分钟。", focus / 60)];
        if !tasks.is_empty() { lines.push(format!("完成了 {} 件事项：{}", tasks.len(), tasks.join("；"))); }
        if !failed.is_empty() { lines.push(format!("遇到过 {} 次失败，之后可以从这些地方继续：{}", failed.len(), failed.join("；"))); }
        lines.join("\n")
    }
}

mod activity {
    use std::{
        collections::HashMap,
        sync::{Arc, atomic::{AtomicU8, Ordering}},
        thread,
        time::Duration,
    };
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
        protocol::{wl_registry, wl_seat}};
    use wayland_protocols::ext::idle_notify::v1::client::{
        ext_idle_notifier_v1::ExtIdleNotifierV1,
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    };

    pub const UNKNOWN: u8 = 0;
    pub const ACTIVE: u8 = 1;
    pub const IDLE: u8 = 2;

    struct Seat {
        proxy: wl_seat::WlSeat,
        notification: Option<ExtIdleNotificationV1>,
        idle: bool,
    }

    struct State {
        activity: Arc<AtomicU8>,
        notifier: Option<(u32, ExtIdleNotifierV1)>,
        seats: HashMap<u32, Seat>,
    }

    impl State {
        fn subscribe(&mut self, handle: &QueueHandle<Self>) {
            let Some((_, notifier)) = &self.notifier else { return; };
            for (&name, seat) in &mut self.seats {
                if seat.notification.is_some() { continue; }
                let notification = if notifier.version() >= 2 {
                    notifier.get_input_idle_notification(60_000, &seat.proxy, handle, name)
                } else {
                    notifier.get_idle_notification(60_000, &seat.proxy, handle, name)
                };
                seat.notification = Some(notification);
                seat.idle = false;
            }
            self.publish();
        }

        fn publish(&self) {
            let value = if self.notifier.is_none() || self.seats.is_empty() {
                UNKNOWN
            } else if self.seats.values().all(|seat| seat.idle) {
                IDLE
            } else {
                ACTIVE
            };
            self.activity.store(value, Ordering::Relaxed);
        }
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for State {
        fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event,
            _: &(), _: &Connection, handle: &QueueHandle<Self>) {
            match event {
                wl_registry::Event::Global { name, interface, version } => {
                    match interface.as_str() {
                        "wl_seat" => {
                            let proxy = registry.bind(name, version.min(7), handle, ());
                            state.seats.insert(name, Seat { proxy, notification: None, idle: false });
                        }
                        "ext_idle_notifier_v1" if state.notifier.is_none() => {
                            state.notifier = Some((name, registry.bind(name, version.min(2), handle, ())));
                        }
                        _ => return,
                    }
                    state.subscribe(handle);
                }
                wl_registry::Event::GlobalRemove { name } => {
                    if state.notifier.as_ref().is_some_and(|(id, _)| *id == name) {
                        for seat in state.seats.values_mut() {
                            if let Some(notification) = seat.notification.take() { notification.destroy(); }
                        }
                        if let Some((_, notifier)) = state.notifier.take() { notifier.destroy(); }
                    }
                    if let Some(seat) = state.seats.remove(&name) {
                        if let Some(notification) = seat.notification { notification.destroy(); }
                        if seat.proxy.version() >= 5 { seat.proxy.release(); }
                    }
                    state.publish();
                }
                _ => {}
            }
        }
    }

    delegate_noop!(State: ignore wl_seat::WlSeat);
    delegate_noop!(State: ignore ExtIdleNotifierV1);

    impl Dispatch<ExtIdleNotificationV1, u32> for State {
        fn event(state: &mut Self, _: &ExtIdleNotificationV1, event: ext_idle_notification_v1::Event,
            name: &u32, _: &Connection, _: &QueueHandle<Self>) {
            if let Some(seat) = state.seats.get_mut(name) {
                match event {
                    ext_idle_notification_v1::Event::Idled => seat.idle = true,
                    ext_idle_notification_v1::Event::Resumed => seat.idle = false,
                    _ => return,
                }
                state.publish();
            }
        }
    }

    fn listen(activity: Arc<AtomicU8>) -> Result<(), Box<dyn std::error::Error>> {
        let connection = Connection::connect_to_env()?;
        let mut queue = connection.new_event_queue();
        let handle = queue.handle();
        let _registry = connection.display().get_registry(&handle, ());
        let mut state = State { activity, notifier: None, seats: HashMap::new() };
        queue.roundtrip(&mut state)?;
        if state.notifier.is_none() {
            return Err("compositor does not advertise ext-idle-notify-v1".into());
        }
        eprintln!("Anima: Wayland idle sensing connected");
        loop {
            queue.blocking_dispatch(&mut state)?;
            if state.notifier.is_none() { return Err("Wayland idle notifier removed".into()); }
        }
    }

    pub fn start() -> Arc<AtomicU8> {
        let activity = Arc::new(AtomicU8::new(UNKNOWN));
        let shared = activity.clone();
        thread::spawn(move || loop {
            if let Err(error) = listen(shared.clone()) {
                shared.store(UNKNOWN, Ordering::Relaxed);
                eprintln!("Anima: activity unavailable: {error}");
            }
            thread::sleep(Duration::from_secs(30));
        });
        activity
    }
}

struct Notice {
    mood: &'static str,
    title: &'static str,
    body: String,
    reason: String,
    actions: Vec<&'static str>,
    kind: &'static str,
    created: Instant,
    model_checked: bool,
    not_before: Instant,
    advice: Option<std::sync::mpsc::Receiver<crate::cognition::Advice>>,
    recovered_from: Option<&'static str>,
}

impl Notice {
    fn urgent(&self) -> bool {
        matches!(self.mood, "alert" | "urgent")
    }

    fn discretionary(&self) -> bool {
        matches!(self.kind, "greeting" | "anniversary" | "night" | "cpu" | "recovery" | "return" | "affection")
            && !self.urgent()
    }
}

fn recent_dismissals() -> usize {
    let since = Local::now() - chrono::Duration::hours(24);
    memories().iter().rev().filter(|entry| {
        entry["kind"] == "feedback" && entry["time"].as_str()
            .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
            .is_some_and(|time| time.with_timezone(&Local) >= since)
    }).take(8).filter(|entry| {
        entry["text"].as_str().is_some_and(|text| text.ends_with(":2"))
    }).count()
}

fn notify(notice: &Notice, topic: Option<&str>) -> Option<Child> {
    let mut body = notice.body.clone();
    {
        if let Some(rules) = crate::cognition::config_section("reminders").and_then(|value| value.as_array().cloned()) {
            for rule in rules.iter().take(50).filter(|rule| rule["event"].as_str() == Some(notice.kind)) {
                if let Some(message) = rule["message"].as_str() {
                    body.push('\n');
                    body.extend(message.chars().take(200));
                }
            }
        }
    }
    let mut command = Command::new(std::env::current_exe().ok()?);
    if notice.kind == "affection" { command.env("ANIMA_TOPIC", topic.unwrap_or("")); }
    let child = command
        .args([if topic.is_some() { "topic-popup" } else { "event-popup" }, notice.kind, notice.mood, notice.title, &body, &notice.reason])
        .args(&notice.actions).spawn().map_err(|e| eprintln!("Anima: {e}")).ok();
    child
}

fn notice(mood: &'static str, title: &'static str, body: impl Into<String>, reason: impl Into<String>, kind: &'static str, actions: Vec<&'static str>) -> Notice {
    remember("system-event", kind);
    Notice { mood, title, body: body.into(), reason: reason.into(), actions, kind, created: Instant::now(), model_checked: false, not_before: Instant::now(), advice: None, recovered_from: None }
}

fn trend(samples: &VecDeque<f32>) -> String {
    let symbols = ['▁','▂','▃','▄','▅','▆','▇','█'];
    let min = samples.iter().copied().fold(f32::INFINITY, f32::min);
    let max = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    samples.iter().map(|&value| symbols[(((value-min)/(max-min).max(1.))*7.).round().clamp(0.,7.) as usize]).collect()
}

/// Track confirmed resource and service transitions independently.
#[derive(Default)]
struct Health {
    disks: BTreeMap<PathBuf, u8>,
    batteries: BTreeMap<PathBuf, u8>,
    network: Option<bool>,
    network_candidate: Option<(bool, u8)>,
    services: BTreeMap<&'static str, HashSet<String>>,
}

fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let result = Command::new("timeout").args(["3s", program]).args(arguments)
        .env("LC_ALL", "C").output().ok()?;
    if !result.status.success() { return None; }
    String::from_utf8(result.stdout).ok()
}

impl Health {
    fn sample(&mut self, disks: &mut Disks, pending: &mut VecDeque<Notice>) {
        self.disk(disks, pending);
        self.battery(pending);
        self.network(pending);
        self.services(pending);
    }

    fn disk(&mut self, disks: &mut Disks, pending: &mut VecDeque<Notice>) {
        disks.refresh_list();
        disks.refresh();
        let mut present = HashSet::new();
        for disk in disks.list() {
            let mount = disk.mount_point();
            // Ignore read-only virtual mounts and individual container overlays.
            if !matches!(disk.file_system().to_str(), Some("ext4" | "btrfs" | "xfs" | "f2fs" | "zfs" | "vfat" | "exfat" | "ntfs" | "ntfs3" | "ext3" | "ext2" | "bcachefs"))
                || disk.total_space() == 0 || mount.starts_with("/nix/store") {
                continue;
            }
            present.insert(mount.to_path_buf());
            let free = disk.available_space();
            let percent = free as f64 * 100. / disk.total_space() as f64;
            let previous = self.disks.get(mount).copied().unwrap_or(0);
            let level = if percent <= 5. { 2 } else if percent <= 10. { 1 }
                else if percent >= 15. { 0 } else { previous };
            let reason = format!("挂载点 {}，剩余 {:.1}%（{:.1} GiB）。", mount.display(), percent, free as f64 / 1073741824.);
            if level > previous {
                pending.push_back(notice("alert", "我的存储空间快满了",
                    format!("{} 的剩余空间不多了。抽空整理一下吧。", mount.display()), reason, "disk", vec![]));
            } else if previous > 0 && level == 0 {
                pending.push_back(notice("joy", "又有空间啦", "存储空间恢复正常，可以安心继续工作了。", reason, "disk", vec![]));
            }
            self.disks.insert(mount.to_path_buf(), level);
        }
        self.disks.retain(|mount, _| present.contains(mount));
    }

    fn battery(&mut self, pending: &mut VecDeque<Notice>) {
        let Ok(entries) = fs::read_dir("/sys/class/power_supply") else { return; };
        let mut present = HashSet::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let read = |name: &str| fs::read_to_string(path.join(name)).ok().map(|v| v.trim().to_owned());
            if read("type").as_deref() != Some("Battery") || read("scope").as_deref() == Some("Device")
                || read("present").as_deref() == Some("0") { continue; }
            present.insert(path.clone());
            let Some(percent) = read("capacity").and_then(|v| v.parse::<u8>().ok()).filter(|v| *v <= 100) else { continue; };
            let Some(status) = read("status") else { continue; };
            let previous = self.batteries.get(&path).copied().unwrap_or(0);
            let charging = matches!(status.as_str(), "Charging" | "Full");
            let level = if charging || percent >= 25 { 0 }
                else if status != "Discharging" { previous }
                else if percent <= 5 { 3 } else if percent <= 10 { 2 } else if percent <= 20 { 1 } else { previous };
            let reason = format!("{} 电量 {}%，状态 {}。", entry.file_name().to_string_lossy(), percent, status);
            if level > previous {
                let title = if level >= 2 { "我快没电了" } else { "给我充会儿电吧" };
                pending.push_back(notice("alert", title, format!("电量只剩 {percent}%，记得接上电源，先保存工作哦。"), reason, "battery", vec![]));
            } else if previous > 0 && level == 0 {
                let body = if charging { "收到电源啦，谢谢你照顾我。" } else { "电量已经回到安全范围啦。" };
                pending.push_back(notice("joy", "安心啦", body, reason, "battery", vec![]));
            }
            self.batteries.insert(path, level);
        }
        self.batteries.retain(|path, _| present.contains(path));
    }

    fn network(&mut self, pending: &mut VecDeque<Notice>) {
        // NetworkManager's own connectivity state avoids external probes.
        let Some(raw) = output("nmcli", &["-t", "-f", "STATE,CONNECTIVITY", "general"]) else { return; };
        let Some((state, connectivity)) = raw.trim().split_once(':') else { return; };
        let online = match state {
            "connected" if matches!(connectivity, "full" | "unknown") => true,
            "connected" | "connected (local only)" | "connected (site only)" | "disconnected" | "asleep" => false,
            _ => return,
        };
        let count = self.network_candidate.filter(|(value, _)| *value == online).map_or(1, |(_, count)| count.saturating_add(1));
        self.network_candidate = Some((online, count));
        if count < 2 || self.network == Some(online) { return; }
        let previous = self.network.replace(online);
        let reason = format!("NetworkManager 状态 {}，连通性 {}（连续两次采样）。", state, connectivity);
        if !online {
            pending.push_back(notice("alert", "网络有点不稳定", "连接暂时不可用，等它恢复了我再告诉你。", reason, "network", vec![]));
        } else if previous == Some(false) {
            pending.push_back(notice("joy", "网络回来了", "又能连上网络啦，可以继续了。", reason, "network", vec![]));
        }
    }

    fn services(&mut self, pending: &mut VecDeque<Notice>) {
        for scope in ["--system", "--user"] {
            let Some(raw) = output("systemctl", &[scope, "list-units", "--state=failed", "--type=service", "--no-legend", "--no-pager", "--plain"]) else { continue; };
            let current: HashSet<String> = raw.lines().filter_map(|line| line.split_whitespace().next())
                .filter(|unit| unit.ends_with(".service")).map(str::to_owned).collect();
            let previous = self.services.entry(scope).or_default();
            let mut failed: Vec<_> = current.difference(previous).cloned().collect();
            failed.sort();
            if !failed.is_empty() {
                pending.push_back(notice("alert", "有服务遇到了一点麻烦",
                    format!("有 {} 个服务出现故障，我帮你记下来了。", failed.len()),
                    format!("{}：\n{}\n可通过 systemctl {} status 查看详情。", scope, failed.join("\n"), scope), "service", vec![]));
            }
            let mut recovered: Vec<_> = previous.difference(&current).cloned().collect();
            recovered.sort();
            if !recovered.is_empty() {
                pending.push_back(notice("joy", "故障状态已经解除", "之前出问题的服务已退出失败状态。", format!("{}：\n{}", scope, recovered.join("\n")), "service", vec![]));
            }
            *previous = current;
        }
    }
}

fn scheduled_reminders(clock: &chrono::DateTime<Local>, pending: &mut VecDeque<Notice>, fired: &mut HashSet<String>) {
    let Some(rules) = crate::cognition::config_section("reminders").and_then(|value| value.as_array().cloned()) else { return; };
    let time = clock.format("%H:%M").to_string();
    let date = clock.format("%Y-%m-%d").to_string();
    fired.retain(|key| key.starts_with(&date));
    for rule in rules.iter().take(50) {
        if rule["time"].as_str() != Some(time.as_str()) { continue; }
        let Some(message) = rule["message"].as_str().filter(|s| !s.trim().is_empty()) else { continue; };
        let key = format!("{date}:{}:{message}", time);
        if fired.insert(key) {
            pending.push_back(notice("care", "你的日程提醒", message.chars().take(300).collect::<String>(), format!("你设置的 {time} 定时提醒。"), "schedule", vec![]));
        }
    }
}

#[derive(Default)]
struct HeatTracker {
    since: Option<Instant>,
    last: Option<Instant>,
    hot: bool,
    shown: bool,
}

impl HeatTracker {
    fn sample(&mut self, now: Instant, temperature: f32) -> Option<&'static str> {
        let previous = self.last.replace(now);
        if self.hot {
            if temperature > 0. && temperature < 75. {
                self.hot = false;
                return std::mem::take(&mut self.shown).then_some("recovery");
            }
            return None;
        }
        if !temperature.is_finite() || temperature < 85. {
            self.since = None;
            return None;
        }
        if previous.is_some_and(|last| now.duration_since(last) > Duration::from_secs(20)) {
            self.since = None;
        }
        if now.duration_since(*self.since.get_or_insert(now)) < Duration::from_secs(180) {
            return None;
        }
        self.since = None;
        self.hot = true;
        Some("heat")
    }
}

#[cfg(test)]
mod heat_tests {
    use super::*;

    #[test]
    fn requires_three_continuous_minutes_and_recovers_once() {
        let start = Instant::now();
        let mut heat = HeatTracker::default();
        for seconds in (0..180).step_by(10).chain([179]) {
            assert_eq!(heat.sample(start + Duration::from_secs(seconds), 85.), None);
        }
        assert_eq!(heat.sample(start + Duration::from_secs(180), 85.), Some("heat"));
        heat.shown = true;
        for (seconds, value) in [(190, 91.), (200, 75.), (210, 0.)] {
            assert_eq!(heat.sample(start + Duration::from_secs(seconds), value), None);
        }
        assert_eq!(heat.sample(start + Duration::from_secs(220), 74.), Some("recovery"));
        assert_eq!(heat.sample(start + Duration::from_secs(230), 74.), None);
    }

    #[test]
    fn interruptions_reset_timing_and_unsent_alerts_have_no_recovery() {
        let start = Instant::now();
        let mut heat = HeatTracker::default();
        for seconds in (0..180).step_by(10) {
            assert_eq!(heat.sample(start + Duration::from_secs(seconds), 90.), None);
        }
        assert_eq!(heat.sample(start + Duration::from_secs(180), 84.), None);
        assert_eq!(heat.sample(start + Duration::from_secs(190), 90.), None);
        for seconds in (400..580).step_by(10) {
            assert_eq!(heat.sample(start + Duration::from_secs(seconds), 90.), None);
        }
        assert_eq!(heat.sample(start + Duration::from_secs(580), 90.), Some("heat"));
        assert_eq!(heat.sample(start + Duration::from_secs(590), 70.), None);
    }
}

#[derive(Default)]
struct Planner {
    review: Option<std::sync::mpsc::Receiver<crate::cognition::Advice>>,
    started: Option<Instant>,
    choice: Option<String>,
}

impl Planner {
    fn poll(&mut self, now: Instant, moment: &crate::affection::Moment, permitted: bool) -> i64 {
        use crate::cognition::Advice;
        if !crate::cognition::model_decisions_enabled() || !moment.companion_mode {
            *self = Self::default();
            return 0;
        }
        let elapsed = self.started.map_or(900, |start| now.duration_since(start).as_secs());
        if let Some(receiver) = &self.review {
            let result = receiver.try_recv();
            if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) && elapsed < 20 { return 0; }
            self.review = None;
            match result {
                Ok(Advice::Pick(key)) => self.choice = Some(key),
                Ok(Advice::Skip) => { remember("decision", "affection:model-skip"); return 900; }
                Ok(Advice::Wait) => { remember("decision", "affection:model-defer"); return 120; }
                _ => {}
            }
        }
        if elapsed >= 900 {
            self.choice = None;
            if permitted && moment.active && !moment.quiet && !moment.resting && moment.dismissals < 3
                && moment.sent_today < moment.daily_limit && moment.since_contact >= 900 {
                let (sender, receiver) = std::sync::mpsc::channel();
                self.started = Some(now);
                self.review = Some(receiver);
                let (hour, focus, dismissals) = (moment.hour, moment.focused_seconds / 60, moment.dismissals);
                thread::spawn(move || {
                    let _ = sender.send(crate::cognition::model_decision("affection", hour, focus, dismissals));
                });
            }
        }
        0
    }
}

pub fn schedule_status() -> io::Result<Value> {
    let path = state_dir()?.join("schedule.json");
    let mut status: Value = serde_json::from_slice(&fs::read(path)?)?;
    status["stale"] = json!(Local::now().timestamp() - status["timestamp"].as_i64().unwrap_or(0) > 45);
    Ok(status)
}

/// A small, local heartbeat that lets the companion surface its current presence.
/// It is intentionally written atomically so the tray UI and external integrations
/// can read it while the daemon is running.
pub fn presence_status() -> io::Result<Value> {
    let path = state_dir()?.join("presence.json");
    let mut status: Value = serde_json::from_slice(&fs::read(path)?)?;
    status["stale"] = json!(Local::now().timestamp() - status["timestamp"].as_i64().unwrap_or(0) > 30);
    Ok(status)
}

fn save_schedule(status: Value) -> io::Result<()> {
    let dir = state_dir()?;
    let temp = dir.join("schedule.tmp");
    fs::write(&temp, status.to_string())?;
    fs::rename(temp, dir.join("schedule.json"))
}

fn save_presence(status: Value) -> io::Result<()> {
    let dir = state_dir()?;
    let temp = dir.join("presence.tmp");
    fs::write(&temp, status.to_string())?;
    fs::rename(temp, dir.join("presence.json"))
}

pub fn run() {
    crate::search::warm_cache();
    let activity = activity::start();
    let mut system = System::new();
    let mut components = Components::new_with_refreshed_list();
    let mut disks = Disks::new_with_refreshed_list();
    let mut health = Health::default();
    let mut health_sample = None;
    let mut memory_high = false;
    let mut heat = HeatTracker::default();
    let mut cpu_high = 0;
    let mut cpu_reported = false;
    let mut active_seconds = 0;
    let mut idle_seconds = 0;
    let mut welcomed_from_idle = false;
    let mut preferred_focus = crate::cognition::focus_seconds(crate::memory::focus_preference());
    let mut focus_batch = 0_u64;
    let mut focus_target = preferred_focus;
    let mut last_sample = Instant::now();
    let mut last_app_sample = Instant::now() - Duration::from_secs(30);
    let mut pending = VecDeque::new();
    let mut window: Option<(Notice, Child)> = None;
    let mut topic_source = None;
    let mut extra_pause = crate::initiative::pacing(&memories());
    let mut temperatures = VecDeque::new();
    let mut loads = VecDeque::new();
    let mut greeted: HashSet<String> = memories().iter().filter(|e| e["kind"] == "greeting")
        .filter_map(|e| e["text"].as_str().map(str::to_owned)).collect();
    let mut delayed: Vec<(Instant, Notice)> = Vec::new();
    let mut night_sent = false;
    let mut scheduled = HashSet::new();
    let mut weather = crate::weather::watch::Watch::default();
    let mut rest_until: Option<Instant> = None;
    let mut dismissals = recent_dismissals();
    let mut last_discretionary: Option<Instant> = None;
    let mut last_learning_refresh = Instant::now();
    let mut last_contact = Local::now().timestamp();
    let mut last_notice = 0;
    let mut affection_snooze_until = 0;
    let mut memory_revision = None;
    let mut last_reason = String::new();
    let mut planner = Planner::default();
    let mut affection_day = String::new();
    let mut affection_count = 0;

    loop {
        system.refresh_cpu_usage();
        system.refresh_memory();
        components.refresh();
        let clock = Local::now();
        let today = clock.format("%Y-%m-%d").to_string();
        let now = Instant::now();
        let stamp = clock.timestamp();
        let revision = state_dir().ok().and_then(|dir| fs::metadata(dir.join("memory.jsonl")).ok())
            .and_then(|meta| meta.modified().ok());
        if affection_day != today || revision != memory_revision {
            if affection_day != today { crate::initiative::consolidate(clock); }
            memory_revision = revision;
            let history = crate::affection::restore(&memories(), clock);
            if let Some(contact) = history.contact { last_contact = contact; }
            if let Some(notice) = history.notice { last_notice = notice; }
            affection_snooze_until = affection_snooze_until.max(history.paused_until);
            night_sent = history.night;
            affection_count = history.count;
            affection_day = today.clone();
        }
        if now.duration_since(last_learning_refresh) >= Duration::from_secs(300) {
            let updated = crate::cognition::focus_seconds(crate::memory::focus_preference());
            if focus_target == preferred_focus { focus_target = updated; }
            preferred_focus = updated;
            dismissals = recent_dismissals();
            extra_pause = crate::initiative::pacing(&memories());
            last_learning_refresh = now;
        }
        let interval = now.duration_since(last_sample).as_secs().min(10);
        last_sample = now;
        let activity_state = activity.load(std::sync::atomic::Ordering::Relaxed);
        let active = activity_state == activity::ACTIVE;
        let window_context = crate::actions::current_window().unwrap_or_else(|| json!({}));
        let app = ["app_id", "class", "initialClass", "class_name"].iter()
            .find_map(|key| window_context.get(*key).and_then(Value::as_str));
        let title = window_context.get("title").and_then(Value::as_str)
            .map(|value| value.chars().take(160).collect::<String>());
        let phase = if !active { "away" } else if rest_until.is_some() { "resting" }
            else if active_seconds >= 60 { "focused" } else { "present" };
        if let Err(error) = save_presence(json!({
            "timestamp": stamp, "updated_at": clock.to_rfc3339(), "active": active,
            "phase": phase, "app": app, "title": title, "focus_seconds": active_seconds,
            "heartbeat": "alive"
        })) { eprintln!("Anima presence: {error}"); }
        scheduled_reminders(&clock, &mut pending, &mut scheduled);
        if let Some(update) = weather.tick(stamp) {
            pending.retain(|event| event.kind != "weather");
            if let Some(body) = update {
                pending.push_back(notice("care", "出门前，留意一下天气", body,
                    "按固定城市检查高德实况和中央气象台近期预警。", "weather", vec![]));
            }
        }
        if active { crate::actions::scheduled_automations(&clock, None); }
        if health_sample.is_none_or(|last: Instant| now.duration_since(last) >= Duration::from_secs(30)) {
            health.sample(&mut disks, &mut pending);
            health_sample = Some(now);
        }

        if active && greeted.insert(today.clone()) {
            remember("greeting", &today);
            let name = crate::cognition::greeting_name();
            let title = if clock.hour() < 12 { "早上好" } else { "欢迎回来" };
            let events = crate::calendar::today(clock.date_naive());
            let body = format!("{name}，{}", crate::calendar::greeting(&events));
            pending.push_back(notice("calm", title, body, "今天首次检测到桌面活动。", "greeting", vec!["回顾昨天"]));
            if let Some(first) = memories().iter().find_map(|e| e["time"].as_str().map(str::to_owned)) {
                if first.get(5..10) == today.get(5..10) && first.get(..10) != Some(today.as_str()) {
                    pending.push_back(notice("joy", "又一起走过一年", "今天是我们初次留下记忆的日子。", "本地记忆的首次记录日期。", "anniversary", vec![]));
                }
            }
        }
        let returning_from_idle = active && idle_seconds >= 600 && !welcomed_from_idle;
        if active {
            if now.duration_since(last_app_sample) >= Duration::from_secs(30) {
                last_app_sample = now;
                thread::spawn(crate::initiative::sample);
            }
            idle_seconds = 0;
            if returning_from_idle {
                welcomed_from_idle = true;
                remember("presence", "returned-after-idle");
                pending.push_back(notice("care", "回来啦", "刚才离开了一会儿。现在感觉怎么样？准备好后，我们接着来。", "Wayland 空闲检测显示你离开了至少 10 分钟后重新活动。", "return", vec!["回顾刚才", "先休息一下"]));
            }
            if rest_until.is_none_or(|until| now >= until) {
                active_seconds += interval;
                focus_batch += interval;
                if focus_batch >= 60 {
                    remember("focus", &focus_batch.to_string());
                    focus_batch = 0;
                }
            }
        } else if activity_state == activity::IDLE {
            if idle_seconds == 0 { welcomed_from_idle = false; }
            idle_seconds += interval;
            if idle_seconds >= 300 { active_seconds = 0; }
        } else {
            idle_seconds = 0;
            active_seconds = 0;
            welcomed_from_idle = false;
        }
        if active_seconds >= focus_target && active && crate::cognition::reminders_enabled() {
            pending.push_back(notice("care", "放慢一点", format!("已经陪你专注了约 {} 分钟。喝口水，活动一下肩膀吧。", active_seconds / 60),
                "Wayland 空闲检测显示桌面持续活跃。", "break", vec!["休息 5 分钟", "再工作 20 分钟"]));
            active_seconds = 0;
            focus_target = preferred_focus;
        }
        let minute = clock.hour() * 60 + clock.minute();
        let night_start = crate::cognition::night_start();
        let night_window = (night_start..night_start + 30).contains(&minute)
            && crate::cognition::reminders_enabled() && !night_sent;
        if active && night_window && !pending.iter().any(|event| event.kind == "night") {
            pending.push_back(notice("night", "准备收尾啦", "今天也很努力。手上的事可以慢慢收尾了。", "到了今天的收尾时间。", "night", vec!["回顾今天"]));
        }
        if rest_until.is_some_and(|until| now >= until) {
            rest_until = None;
            pending.push_back(notice("calm", "欢迎回来", "五分钟过去了，准备好了就继续吧。", "休息计时结束。", "rest", vec![]));
        }

        let (interval_seconds, daily_limit) = crate::cognition::affection_pacing();
        let interval_seconds = interval_seconds + if crate::cognition::learning_enabled() { extra_pause } else { 0 };
        let name = crate::cognition::greeting_name();
        let moment = crate::affection::Moment {
            active, companion_mode: crate::cognition::interaction_mode() == "companion" && crate::cognition::reminders_enabled(),
            quiet: crate::cognition::quiet_hours(clock.hour()), resting: rest_until.is_some(),
            focused_seconds: active_seconds,
            since_contact: (stamp - last_contact).max(0) as u64,
            since_notice: (stamp - last_notice).max(0) as u64,
            interval_seconds, sent_today: affection_count, daily_limit, dismissals,
            hour: clock.hour(), name: &name,
        };
        if moment.due() && !pending.iter().any(|event| event.kind == "affection") {
            pending.push_back(notice("care", "轻轻陪你一下", "",
                "你启用了主动陪伴。距上次关怀已达到配置间隔，本条不需要回复。", "affection", vec!["聊一会儿", "安静陪我"]));
        }

        let total = system.total_memory();
        let percent = if total > 0 { 100 * system.available_memory() / total } else { 100 };
        if percent <= 15 && !memory_high {
            memory_high = true;
            pending.push_back(notice("alert", "我的记忆空间有点紧张", "可用内存不多啦，先保存一下工作吧。", format!("可用内存 {percent}%（提醒阈值 15%）。"), "memory", vec!["稍后提醒"]));
        } else if percent >= 20 && memory_high {
            memory_high = false;
            pending.push_back(Notice { recovered_from: Some("memory"), ..notice("joy", "呼，轻松多啦", "内存压力缓解了，我们可以继续安心工作。", format!("可用内存恢复到 {percent}%。"), "recovery", vec![]) });
        }

        let temperature = components.iter().filter(|c| {
            let label = c.label().to_lowercase();
            ["cpu","core","package","tctl","tdie","gpu","junction"].iter().any(|part| label.contains(part))
        }).map(|c| c.temperature()).filter(|t| t.is_finite()).fold(0.0_f32, f32::max);
        let usage = system.global_cpu_usage();
        if temperature > 0. {
            temperatures.push_back(temperature);
            if temperatures.len() > 12 { temperatures.pop_front(); }
        }
        loads.push_back(usage);
        if loads.len() > 12 { loads.pop_front(); }
        match heat.sample(now, temperature) {
            Some("heat") => pending.push_back(notice("alert", "我有点发烫了", format!("当前温度 {temperature:.0}°C，CPU {usage:.0}%。让我歇一会儿吧。"),
                format!("连续 3 分钟达到或超过 85°C。\n温度趋势 {}\nCPU 趋势 {}", trend(&temperatures), trend(&loads)), "heat", vec!["稍后提醒"])),
            Some("recovery") => pending.push_back(Notice { recovered_from: Some("heat"), ..notice("joy", "终于凉快下来了", "温度恢复了，谢谢你照顾我。", format!("温度 {temperature:.0}°C。"), "recovery", vec![]) }),
            _ => {}
        }
        let hot = heat.hot;

        if usage > 85. { cpu_high += 1; } else { cpu_high = 0; cpu_reported = false; }
        // Two samples are needed to calculate per-process CPU usage.
        if (5..=6).contains(&cpu_high) && !cpu_reported {
            system.refresh_processes_specifics(ProcessesToUpdate::All, ProcessRefreshKind::new().with_cpu());
        }
        if cpu_high >= 6 && !cpu_reported {
            cpu_reported = true;
            let name = system.processes().values().max_by(|a,b| a.cpu_usage().total_cmp(&b.cpu_usage()))
                .map(|p| p.name().to_string_lossy().into_owned()).unwrap_or_else(|| "未知进程".into());
            let compiling = ["rustc","cargo","gcc","clang","cc1","nix","nix-daemon"].iter().any(|prefix| name.starts_with(prefix));
            let body = if compiling { format!("正在努力帮你构建，{name} 还在忙，可能需要一点时间。") }
                else if !active { format!("你离开时，{name} 仍在忙个不停。") }
                else if clock.hour() >= 23 { format!("这么晚了，{name} 还在运行。等任务结束就休息吧。") }
                else { format!("{name} 当前占用较高，要一起看看吗？") };
            pending.push_back(notice("care", "我已经忙了一阵子", body, format!("CPU {usage:.0}%，连续 6 次采样超过 85%。\n趋势 {}", trend(&loads)), "cpu", vec!["稍后提醒"]));
        }

        if let Some((event, child)) = window.as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                let code = status.code().unwrap_or(2);
                remember("feedback", &format!("{}:{code}", event.kind));
                if event.kind == "affection" {
                    if let Some(source) = topic_source.take() {
                        if matches!(code, 2 | 10 | 11) { remember("topic-feedback", &format!("{source}:{code}")); }
                    }
                    extra_pause = crate::initiative::pacing(&memories());
                }
                dismissals = recent_dismissals();
                if event.kind == "break" {
                    preferred_focus = crate::cognition::focus_seconds(crate::memory::focus_preference());
                    focus_target = preferred_focus;
                }
                match (event.kind, code) {
                    ("break", 10) => { rest_until = Some(now + Duration::from_secs(300)); active_seconds = 0; }
                    ("break", 11) => { focus_target = 1200; active_seconds = 0; }
                    ("heat" | "memory" | "cpu", 10) => {
                        delayed.push((now + Duration::from_secs(300), notice(event.mood,event.title,event.body.clone(),event.reason.clone(),event.kind,event.actions.clone())));
                    }
                    ("night", 10) => pending.push_back(notice("joy", "今日回顾", review(), "本地任务记忆。", "review", vec![])),
                    ("greeting", 10) => pending.push_back(notice("joy", "昨日回顾", review_day(clock.date_naive().pred_opt().unwrap()), "本地任务记忆。", "review", vec![])),
                    ("return", 10) => pending.push_back(notice("calm", "刚才进行到这里", review(), "根据本地任务记忆整理最近完成事项。", "review", vec![])),
                    ("return", 11) => { rest_until = Some(now + Duration::from_secs(300)); active_seconds = 0; },
                    ("affection", 11) => { affection_snooze_until = stamp + 3600; },
                    _ => {}
                }
                window = None;
            }
        }
        if !hot { delayed.retain(|(_, event)| event.kind != "heat"); }
        if let Some(index) = delayed.iter().position(|(when,_)| now >= *when) {
            {
                let (_, event) = delayed.remove(index);
                let still_relevant = match event.kind { "heat" => hot, "memory" => memory_high, "cpu" => cpu_high >= 6, _ => true };
                if still_relevant { pending.push_back(event); }
            }
        }
        // Discard obsolete resource notices and stale optional greetings.
        pending.retain(|event| {
            let relevant = match event.kind {
                "heat" => hot,
                "weather" => now.saturating_duration_since(event.created) < Duration::from_secs(3600),
                "recovery" => now.saturating_duration_since(event.created) < Duration::from_secs(300)
                    && match event.recovered_from {
                        Some("heat") => !hot && temperature > 0. && temperature < 85.,
                        Some("memory") => !memory_high,
                        _ => true,
                    },
                "memory" => memory_high,
                "cpu" => cpu_high >= 6,
                "break" => idle_seconds < 300 && rest_until.is_none(),
                "affection" => return moment.due(),
                "night" => night_window,
                _ => true,
            };
            relevant && (!event.discretionary() || now.saturating_duration_since(event.created) < Duration::from_secs(1800))
        });
        for event in &mut pending {
            if let Some(receiver) = &event.advice {
                match receiver.try_recv() {
                    Ok(advice) => {
                        event.advice = None;
                        match advice {
                            crate::cognition::Advice::Show | crate::cognition::Advice::Pick(_) | crate::cognition::Advice::Skip => {}
                            crate::cognition::Advice::Wait => {
                                event.not_before = now + Duration::from_secs(120);
                                remember("decision", &format!("{}:model-defer", event.kind));
                            }
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => { event.advice = None; }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        let priority_pending = pending.iter().any(|event| matches!(event.kind, "greeting" | "return" | "night" | "anniversary")
            && (event.kind == "night" || active_seconds < preferred_focus / 2));
        let pause = planner.poll(now, &moment, stamp >= affection_snooze_until && window.is_none() && !priority_pending);
        if pause > 0 { affection_snooze_until = affection_snooze_until.max(stamp + pause); }
        let mut reason = moment.reason();
        if reason == "ready" {
            reason = if stamp < affection_snooze_until { "paused" }
                else if window.is_some() { "popup" }
                else if priority_pending { "priority" }
                else if planner.review.is_some() { "evaluating" }
                else { "ready" };
        }
        if window.is_none() {
            let mode = crate::cognition::interaction_mode();
            let gap = Duration::from_secs(if mode == "quiet" { 1800 } else if crate::cognition::learning_enabled() && dismissals >= 3 { 600 } else { 120 });
            let index = pending.iter().position(Notice::urgent).or_else(|| {
                if !active || mode == "quiet" || crate::cognition::quiet_hours(clock.hour()) { return None; }
                pending.iter().position(|event| !event.discretionary()).or_else(|| {
                    if rest_until.is_some() { return None; }
                    let gap_active = last_discretionary.is_some_and(|last| now.duration_since(last) < gap);
                    pending.iter().enumerate().filter(|(_, event)| {
                        if event.kind == "affection" { return reason == "ready"; }
                        if mode == "work" && !matches!(event.kind, "cpu" | "recovery") { return false; }
                        !gap_active && event.advice.is_none() && now >= event.not_before
                            && (event.kind == "night" || active_seconds < preferred_focus / 2)
                    }).min_by_key(|(_, event)| match event.kind {
                        "night" | "greeting" | "anniversary" | "return" => 0,
                        "affection" => 1,
                        _ => 2,
                    }).map(|(index, _)| index)
                })
            });
            if let Some(index) = index {
                let event = &mut pending[index];
                if event.kind != "affection" && event.discretionary() && !event.model_checked && crate::cognition::model_decisions_enabled() {
                    event.model_checked = true;
                    let (sender, receiver) = std::sync::mpsc::channel();
                    event.advice = Some(receiver);
                    let kind = event.kind;
                    let hour = clock.hour();
                    let focus = active_seconds / 60;
                    thread::spawn(move || {
                        let _ = sender.send(crate::cognition::model_decision(kind, hour, focus, dismissals));
                    });
                } else if let Some(mut event) = pending.remove(index) {
                    let mut topic_key = None;
                    if event.kind == "affection" {
                        event.body = crate::affection::invitation(&moment);
                        let topics = crate::initiative::ranked(None);
                        let index = topics.iter().position(|topic| Some(&topic.key) == planner.choice.as_ref()).unwrap_or(0);
                        if let Some(topic) = topics.into_iter().nth(index) {
                            topic_source = Some(topic.source);
                            event.body = topic.question;
                            event.reason = match topic.source {
                                "task" => "来自最近的本地任务结果或昨天未跟进的失败记录。",
                                "activity" => "来自最近半小时的应用类别变化。",
                                "goal" => "来自你明确保存、尚未标记完成的目标。",
                                _ => "来自今天的桌面活跃时间，不代表实际工作时间。",
                            }.into();
                            event.actions[0] = "接着聊";
                            topic_key = Some(topic.key);
                        }
                    }
                    if let Some(child) = notify(&event, topic_key.as_deref()) {
                        if event.kind == "weather" { weather.sent(stamp); }
                        if event.kind == "heat" { heat.shown = true; }
                        if let Some(key) = &topic_key { remember("initiative", key); }
                        remember("notice", event.title);
                        remember("companion-contact", event.kind);
                        crate::actions::scheduled_automations(&clock, Some(event.kind));
                        if event.kind == "affection" { affection_count += 1; reason = "sent"; }
                        if event.kind == "night" { night_sent = true; }
                        last_notice = stamp;
                        if crate::affection::resets_contact(event.kind) {
                            last_contact = stamp;
                            planner = Planner::default();
                            pending.retain(|queued| queued.kind != "affection");
                        }
                        if event.discretionary() { last_discretionary = Some(now); }
                        remember("decision", &format!("{}:show", event.kind));
                        window = Some((event, child));
                    } else if event.kind == "affection" {
                        reason = "spawn-failed";
                        affection_snooze_until = stamp + 60;
                    }
                }
            }
        }
        if reason == "ready" && window.is_some() { reason = "popup"; }
        if last_reason != reason {
            remember("schedule-state", reason);
            last_reason = reason.to_owned();
        }
        if let Err(error) = save_schedule(json!({
            "timestamp":stamp, "updated_at":clock.to_rfc3339(), "reason":reason,
            "pending":pending.iter().any(|event| event.kind == "affection"),
            "active":active, "focus_minutes":active_seconds / 60,
            "sent_today":affection_count, "daily_limit":daily_limit,
            "interval_minutes":interval_seconds / 60, "dismissals":dismissals,
            "paused_seconds":(affection_snooze_until - stamp).max(0),
            "night_at":format!("{:02}:{:02}", night_start / 60, night_start % 60),
            "evaluating":planner.review.is_some(),
            "popup":window.as_ref().map(|(event, _)| event.kind),
            "minimum_wait_seconds":(last_contact + interval_seconds as i64 - stamp)
                .max(last_notice + 300 - stamp).max(affection_snooze_until - stamp).max(moment.wait() as i64)
        })) { eprintln!("Anima schedule: {error}"); }
        thread::sleep(Duration::from_secs(10));
    }
}

/// Send a bounded conversation to the configured model.
pub fn model_request(messages: Vec<Value>) -> Result<String, String> {
    model_request_with_timeout(messages, 120)
}

pub fn model_request_with_timeout(messages: Vec<Value>, timeout: u64) -> Result<String, String> {
    request_model(messages, timeout, false, false)
}

pub fn chat_model_configured() -> bool {
    let config = crate::cognition::config_section("llm").unwrap_or_default();
    [("ANIMA_LLM_URL", "url"), ("ANIMA_LLM_MODEL", "model")].iter().all(|(env, key)| {
        std::env::var(env).ok().or_else(|| config[*key].as_str().map(str::to_owned))
            .is_some_and(|v| !v.trim().is_empty())
    })
}

pub fn chat_request(messages: Vec<Value>) -> Result<String, String> {
    request_model(messages, 120, crate::weather::enabled(), true)
}

fn request_model(messages: Vec<Value>, timeout: u64, weather: bool, agent_tools_enabled: bool) -> Result<String, String> {
    let config = crate::cognition::config_section("llm").unwrap_or(Value::Null);
    let setting = |variable: &str, field: &str| {
        std::env::var(variable).ok().or_else(|| config[field].as_str().map(str::to_owned))
            .filter(|value| !value.trim().is_empty())
    };
    let endpoint = setting("ANIMA_LLM_URL", "url").ok_or("请在 anima/config.json 的 llm 分区中设置 url 或 ANIMA_LLM_URL")?;
    let model = setting("ANIMA_LLM_MODEL", "model").ok_or("请在 anima/config.json 的 llm 分区中设置 model 或 ANIMA_LLM_MODEL")?;
    let protocol = setting("ANIMA_LLM_WIRE_API", "wire_api").unwrap_or_else(|| {
        if endpoint.trim_end_matches('/').ends_with("/responses") { "responses".into() } else { "chat".into() }
    });
    let endpoint = endpoint.trim_end_matches('/');
    let (endpoint, mut request) = match protocol.as_str() {
        "responses" => (
            if endpoint.ends_with("/responses") { endpoint.to_owned() }
            else { format!("{endpoint}/responses") },
            json!({"model": model, "input": messages, "store": false, "stream": false}),
        ),
        "chat" | "chat_completions" => (
            if endpoint.ends_with("/chat/completions") { endpoint.to_owned() }
            else { format!("{endpoint}/chat/completions") },
            json!({"model": model, "messages": messages, "stream": false}),
        ),
        _ => return Err("wire_api 必须为 responses 或 chat".into()),
    };
    let responses = protocol == "responses";
    if agent_tools_enabled {
        request["tools"] = json!(agent_tools(responses, weather));
        request["tool_choice"] = json!("auto");
    }
    let key = setting("ANIMA_LLM_KEY", "api_key");
    for _ in 0..6 {
        let response = send_model(&endpoint, key.as_deref(), timeout, &request)?;
        if !agent_tools_enabled || !append_agent_results(&mut request, &response, responses, weather)? {
            return model_text(&response, responses);
        }
    }
    Err("工具调用次数达到本轮上限，请继续告诉我下一步。".into())
}

fn agent_tools(responses: bool, weather: bool) -> Vec<Value> {
    let mut tools = Vec::new();
    if weather { tools.push(crate::weather::tool(responses)); }
    let mut function = json!({
        "name":"run_command",
        "description":"在用户的本机桌面环境运行一个有明确目的的命令，或调用 anima 自身子命令。可查看状态、诊断系统、搜索文件、启动应用、管理窗口、读取文档和执行开发工具。不要为了探索而运行命令。涉及删除或修改文件的命令会先请求用户确认。若输出包含疑似密钥或凭据，会先请求用户确认后才把内容交给模型。",
        "parameters":{"type":"object","properties":{
            "command":{"type":"string","description":"要在本机执行的完整命令。"}
        },"required":["command"],"additionalProperties":false}
    });
    if responses { function["type"] = json!("function"); tools.push(function); }
    else { tools.push(json!({"type":"function","function":function})); }
    tools
}

fn append_agent_results(request: &mut Value, response: &Value, responses: bool, weather: bool) -> Result<bool, String> {
    let message = &response["choices"][0]["message"];
    let items = if responses { &response["output"] } else { &message["tool_calls"] };
    let calls: Vec<_> = items.as_array().into_iter().flatten()
        .filter(|item| !responses || item["type"] == "function_call").collect();
    if calls.is_empty() { return Ok(false); }
    if calls.len() > 4 { return Err("一次最多执行四个工具调用".into()); }
    let history = request[if responses { "input" } else { "messages" }].as_array_mut().ok_or("无效对话")?;
    if responses { history.extend(items.as_array().unwrap().iter().cloned()); }
    else { history.push(message.clone()); }
    for call in calls {
        let id = call[if responses { "call_id" } else { "id" }].as_str().ok_or("缺少工具调用标识")?;
        let function = if responses { call } else { &call["function"] };
        let output = match function["name"].as_str() {
            Some("get_weather") if weather => crate::weather::call(function),
            Some("run_command") => run_command_tool(function),
            Some(_) => Err("不支持这个工具".into()),
            None => Err("工具名称缺失".into()),
        }.unwrap_or_else(|error| format!("工具执行失败：{error}"));
        history.push(if responses {
            json!({"type":"function_call_output","call_id":id,"output":output})
        } else {
            json!({"role":"tool","tool_call_id":id,"content":output})
        });
    }
    Ok(true)
}

fn run_command_tool(function: &Value) -> Result<String, String> {
    let args: Value = serde_json::from_str(function["arguments"].as_str().unwrap_or_default())
        .map_err(|_| "命令工具参数无效")?;
    let command = args["command"].as_str().map(str::trim)
        .filter(|command| !command.is_empty() && command.len() <= 2000)
        .ok_or("命令为空或超过 2000 字符")?;
    if crate::safety::requires_confirmation(command)
        && !crate::notification::confirm_action(
            if crate::safety::sends_likely_secret(command) { "确认发送敏感信息" } else { "确认文件操作" },
            &format!("Anima 准备执行：\n{command}\n\n文件变更和敏感凭据外发需要确认。"),
        ) {
        return Err("用户取消了需要确认的操作".into());
    }
    let output = Command::new("timeout")
        .args(["60s", "sh", "-lc", command])
        .output()
        .map_err(|error| error.to_string())?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.trim().is_empty() { text.push_str("\n"); text.push_str(&stderr); }
    }
    if text.trim().is_empty() { text = format!("命令完成，退出状态 {}。", output.status.code().unwrap_or(-1)); }
    let text: String = text.chars().take(12000).collect();
    Ok(format!("退出状态 {}\n{}", output.status.code().unwrap_or(-1), text))
}

fn append_weather_results(request: &mut Value, response: &Value, responses: bool,
    run: impl Fn(&Value) -> Result<String, String>) -> Result<bool, String> {
    let message = &response["choices"][0]["message"];
    let items = if responses { &response["output"] } else { &message["tool_calls"] };
    let calls: Vec<_> = items.as_array().into_iter().flatten()
        .filter(|item| !responses || item["type"] == "function_call").collect();
    if calls.is_empty() { return Ok(false); }
    if calls.len() > 4 { return Err("一次最多查询四组天气".into()); }
    let history = request[if responses { "input" } else { "messages" }].as_array_mut().ok_or("无效对话")?;
    if responses {
        history.extend(items.as_array().unwrap().iter().cloned());
    } else {
        history.push(message.clone());
    }
    for call in calls {
        let id = call[if responses { "call_id" } else { "id" }].as_str().ok_or("缺少工具调用标识")?;
        let function = if responses { call } else { &call["function"] };
        let output = run(function).unwrap_or_else(|e| format!("查询失败，不要推测天气：{e}"));
        history.push(if responses {
            json!({"type":"function_call_output","call_id":id,"output":output})
        } else {
            json!({"role":"tool","tool_call_id":id,"content":output})
        });
    }
    Ok(true)
}

#[cfg(test)]
mod weather_tests {
    use super::*;

    #[test]
    fn responses_keeps_call_and_returns_matching_output() {
        let mut request = json!({"input":[]});
        let response = json!({"output":[{"type":"reasoning","id":"r"},
            {"type":"function_call","name":"get_weather","call_id":"c"}]});
        assert!(append_weather_results(&mut request, &response, true, |f| {
            assert_eq!(f["name"], "get_weather");
            Ok("成都 阴".into())
        }).unwrap());
        assert_eq!(request["input"][0]["id"], "r");
        assert_eq!(request["input"][2], json!({"type":"function_call_output","call_id":"c","output":"成都 阴"}));
    }

    #[test]
    fn chat_reports_tool_failure_and_skips_plain_messages() {
        let mut request = json!({"messages":[]});
        let plain = json!({"choices":[{"message":{"content":"你好"}}]});
        assert!(!append_weather_results(&mut request, &plain, false, |_| unreachable!()).unwrap());
        let response = json!({"choices":[{"message":{"role":"assistant","tool_calls":[
            {"id":"c","function":{"name":"get_weather","arguments":"invalid"}}]}}]});
        assert!(append_weather_results(&mut request, &response, false, crate::weather::call).unwrap());
        assert_eq!(request["messages"][1]["tool_call_id"], "c");
        assert!(request["messages"][1]["content"].as_str().unwrap().contains("查询失败"));
    }
}

fn send_model(endpoint: &str, key: Option<&str>, timeout: u64, request: &Value) -> Result<Value, String> {
    if crate::safety::looks_sensitive(&request.to_string())
        && !crate::notification::confirm_action("允许向模型发送敏感内容？", "即将发送的模型请求中检测到疑似系统密钥或凭据。允许后，这段内容会发送给当前配置的模型。") {
        return Err("检测到疑似敏感内容，用户未允许发送给模型".into());
    }
    let mut command = Command::new("curl");
    command.args(["--fail-with-body", "--silent", "--show-error", "--max-time", &timeout.to_string(), "--header", "Content-Type: application/json", "--data-binary", "@-"]);
    if let Some(key) = key {
        // Keep the credential out of curl’s command-line arguments.
        if key.contains(['\r','\n']) { return Err("无效的 API Key".into()); }
        command.env("ANIMA_LLM_KEY", key);
        command.args(["--variable", "%ANIMA_LLM_KEY", "--expand-header", "Authorization: Bearer {{ANIMA_LLM_KEY}}"]);
    }
    command.args(["--", endpoint]);
    use std::process::Stdio;
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    child.stdin.take().ok_or("模型请求通道不可用")?.write_all(request.to_string().as_bytes()).map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        let code = serde_json::from_slice::<Value>(&output.stdout).ok()
            .and_then(|value| value["error"]["code"].as_str().map(str::to_owned));
        return Err(match code {
            Some(code) => format!("模型接口请求失败（{code}）"),
            None => format!("模型接口请求失败，curl 退出码 {}", output.status.code().unwrap_or(-1)),
        });
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("模型接口未返回有效 JSON，请检查 url 和 wire_api：{error}"))
}

fn model_text(response: &Value, responses: bool) -> Result<String, String> {
    if responses {
        let text = response["output"].as_array().into_iter().flatten()
            .filter(|item| item["type"] == "message")
            .flat_map(|item| item["content"].as_array().into_iter().flatten())
            .filter(|content| content["type"] == "output_text")
            .filter_map(|content| content["text"].as_str())
            .collect::<Vec<_>>().join("\n");
        if !text.is_empty() { return Ok(text); }
    } else if let Some(text) = response["choices"][0]["message"]["content"].as_str().filter(|text| !text.is_empty()) {
        return Ok(text.to_owned());
    }
    Err("模型未返回文本".into())
}
