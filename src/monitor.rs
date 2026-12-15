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
    choice: Option<String>,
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
    remember("notice", notice.title);
    remember("companion-contact", notice.kind);
    crate::actions::scheduled_automations(&Local::now(), Some(notice.kind));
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
    command
        .args([if topic.is_some() { "topic-popup" } else { "event-popup" }, notice.kind, notice.mood, notice.title, &body, &notice.reason])
        .args(&notice.actions).spawn().map_err(|e| eprintln!("Anima: {e}")).ok()
}

fn notice(mood: &'static str, title: &'static str, body: impl Into<String>, reason: impl Into<String>, kind: &'static str, actions: Vec<&'static str>) -> Notice {
    remember("system-event", kind);
    Notice { mood, title, body: body.into(), reason: reason.into(), actions, kind, created: Instant::now(), model_checked: false, not_before: Instant::now(), advice: None, choice: None, recovered_from: None }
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

pub fn run() {
    let activity = activity::start();
    let mut system = System::new();
    let mut components = Components::new_with_refreshed_list();
    let mut disks = Disks::new_with_refreshed_list();
    let mut health = Health::default();
    let mut health_sample = None;
    let mut memory_high = false;
    let mut hot = false;
    let mut hot_samples = 0;
    let mut cpu_high = 0;
    let mut cpu_reported = false;
    let mut active_seconds = 0;
    let mut idle_seconds = 0;
    let mut welcomed_from_idle = false;
    let mut preferred_focus = crate::cognition::focus_seconds(crate::memory::focus_preference());
    let mut focus_batch = 0_u64;
    let mut focus_target = preferred_focus;
    let mut last_sample = Instant::now();
    let mut pending = VecDeque::new();
    let mut window: Option<(Notice, Child)> = None;
    let mut topic_source = None;
    let mut extra_pause = crate::initiative::pacing(&memories());
    let mut temperatures = VecDeque::new();
    let mut loads = VecDeque::new();
    let mut greeted: HashSet<String> = memories().iter().filter(|e| e["kind"] == "greeting")
        .filter_map(|e| e["text"].as_str().map(str::to_owned)).collect();
    let mut delayed: Vec<(Instant, Notice)> = Vec::new();
    let mut night_date = String::new();
    let mut scheduled = HashSet::new();
    let mut rest_until: Option<Instant> = None;
    let mut dismissals = recent_dismissals();
    let mut last_discretionary: Option<Instant> = None;
    let mut last_learning_refresh = Instant::now();
    let mut last_contact = Instant::now();
    let mut last_notice = last_contact;
    let mut affection_snooze_until: Option<Instant> = None;
    let mut affection_day = String::new();
    let mut affection_count = 0;

    loop {
        system.refresh_cpu_usage();
        system.refresh_memory();
        components.refresh();
        let clock = Local::now();
        let today = clock.format("%Y-%m-%d").to_string();
        let now = Instant::now();
        if affection_day != today {
            crate::initiative::consolidate(clock);
            affection_day = today.clone();
            affection_count = memories().iter().filter(|entry| entry["kind"] == "companion-contact"
                && entry["text"] == "affection"
                && entry["time"].as_str().is_some_and(|time| time.starts_with(&today))).count();
        }
        if now.duration_since(last_learning_refresh) >= Duration::from_secs(300) {
            let updated = crate::cognition::focus_seconds(crate::memory::focus_preference());
            if focus_target == preferred_focus { focus_target = updated; }
            preferred_focus = updated;
            dismissals = recent_dismissals();
            extra_pause = crate::initiative::pacing(&memories());
            if let Some(time) = memories().iter().rev()
                .filter(|entry| entry["kind"] == "companion-contact" && entry["text"] == "chat")
                .find_map(|entry| entry["time"].as_str().and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())) {
                let age = clock.signed_duration_since(time).num_seconds();
                if (0..300).contains(&age) { last_contact = now; }
            }
            last_learning_refresh = now;
        }
        let interval = now.duration_since(last_sample).as_secs().min(10);
        last_sample = now;
        let activity_state = activity.load(std::sync::atomic::Ordering::Relaxed);
        let active = activity_state == activity::ACTIVE;
        scheduled_reminders(&clock, &mut pending, &mut scheduled);
        if active { crate::actions::scheduled_automations(&clock, None); }
        if health_sample.is_none_or(|last: Instant| now.duration_since(last) >= Duration::from_secs(30)) {
            health.sample(&mut disks, &mut pending);
            health_sample = Some(now);
        }

        if active && greeted.insert(today.clone()) {
            remember("greeting", &today);
            let name = crate::cognition::greeting_name();
            let title = if clock.hour() < 12 { "早上好" } else { "欢迎回来" };
            let body = format!("{name}，见到你啦。今天按自己的节奏来，想聊什么都可以慢慢告诉我。 ");
            pending.push_back(notice("calm", title, body, "今天首次检测到桌面活动。", "greeting", vec!["回顾昨天"]));
            if let Some(first) = memories().iter().find_map(|e| e["time"].as_str().map(str::to_owned)) {
                if first.get(5..10) == today.get(5..10) && first.get(..10) != Some(today.as_str()) {
                    pending.push_back(notice("joy", "又一起走过一年", "今天是我们初次留下记忆的日子。", "本地记忆的首次记录日期。", "anniversary", vec![]));
                }
            }
        }
        let returning_from_idle = active && idle_seconds >= 600 && !welcomed_from_idle;
        if active {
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
                    thread::spawn(crate::initiative::sample);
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
        if active && clock.hour() >= 23 && night_date != today {
            night_date = today.clone();
            pending.push_back(notice("night", "夜深了", "今天也很努力。手上的事可以慢慢收尾了。", "本地时间已过 23 点。", "night", vec!["回顾今天"]));
        }
        if rest_until.is_some_and(|until| now >= until) {
            rest_until = None;
            pending.push_back(notice("calm", "欢迎回来", "五分钟过去了，准备好了就继续吧。", "休息计时结束。", "rest", vec![]));
        }

        let (interval_seconds, daily_limit) = crate::cognition::affection_pacing();
        let interval_seconds = interval_seconds + if crate::cognition::learning_enabled() { extra_pause } else { 0 };
        let affection_allowed = {
            let name = crate::cognition::greeting_name();
            let moment = crate::affection::Moment {
                active, companion_mode: crate::cognition::interaction_mode() == "companion",
                quiet: crate::cognition::quiet_hours(clock.hour()) || !crate::cognition::reminders_enabled(),
                resting: rest_until.is_some() || window.is_some()
                    || affection_snooze_until.is_some_and(|until| now < until),
                focused_seconds: active_seconds,
                since_contact: now.saturating_duration_since(last_contact).as_secs(),
                since_notice: now.saturating_duration_since(last_notice).as_secs(),
                interval_seconds, sent_today: affection_count, daily_limit, dismissals,
                hour: clock.hour(), name: &name,
            };
            if !pending.iter().any(|event| event.kind == "affection") {
                if let Some(body) = crate::affection::invitation(&moment) {
                    pending.push_back(notice("care", "轻轻陪你一下", body,
                        "你启用了主动陪伴。距上次关怀已达到配置间隔，本条不需要回复。", "affection", vec!["聊一会儿", "安静陪我"]));
                }
            }
            crate::affection::eligible(&moment)
        };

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
        if temperature >= 85. { hot_samples += 1; } else { hot_samples = 0; }
        if hot_samples >= 3 && !hot {
            hot = true;
            pending.push_back(notice("alert", "我有点发烫了", format!("当前温度 {temperature:.0}°C，CPU {usage:.0}%。让我歇一会儿吧。"),
                format!("连续 3 次采样达到 85°C。\n温度趋势 {}\nCPU 趋势 {}", trend(&temperatures), trend(&loads)), "heat", vec!["稍后提醒"]));
        } else if temperature > 0. && temperature < 75. && hot {
            hot = false;
            pending.push_back(Notice { recovered_from: Some("heat"), ..notice("joy", "终于凉快下来了", "温度恢复了，谢谢你照顾我。", format!("温度 {temperature:.0}°C。"), "recovery", vec![]) });
        }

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
                    ("affection", 11) => { affection_snooze_until = Some(now + Duration::from_secs(3600)); },
                    _ => {}
                }
                window = None;
            }
        }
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
                "recovery" => now.saturating_duration_since(event.created) < Duration::from_secs(300)
                    && match event.recovered_from {
                        Some("heat") => !hot,
                        Some("memory") => !memory_high,
                        _ => true,
                    },
                "memory" => memory_high,
                "cpu" => cpu_high >= 6,
                "break" => idle_seconds < 300 && rest_until.is_none(),
                "affection" => affection_allowed,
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
                            crate::cognition::Advice::Show => {}
                            crate::cognition::Advice::Pick(key) => event.choice = Some(key),
                            crate::cognition::Advice::Skip => {
                                let until = now + Duration::from_secs(900);
                                affection_snooze_until = Some(until);
                                event.not_before = until;
                                remember("decision", "affection:model-skip");
                            }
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
        if window.is_none() {
            let mode = crate::cognition::interaction_mode();
            let gap = Duration::from_secs(if mode == "quiet" { 1800 } else if crate::cognition::learning_enabled() && dismissals >= 3 { 600 } else { 120 });
            let index = pending.iter().position(Notice::urgent).or_else(|| {
                if !active || mode == "quiet" || crate::cognition::quiet_hours(clock.hour()) { return None; }
                pending.iter().position(|event| !event.discretionary()).or_else(|| {
                    if active_seconds >= preferred_focus / 2
                        || rest_until.is_some()
                        || last_discretionary.is_some_and(|last| now.duration_since(last) < gap)
                    { return None; }
                    pending.iter().position(|event| event.advice.is_none() && now >= event.not_before
                        && (mode != "work" || matches!(event.kind, "break" | "cpu" | "recovery" | "review")))
                })
            });
            if let Some(index) = index {
                let event = &mut pending[index];
                if event.discretionary() && !event.model_checked && crate::cognition::model_decisions_enabled() {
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
                        let topics = crate::initiative::ranked(None);
                        let index = topics.iter().position(|topic| Some(&topic.key) == event.choice.as_ref()).unwrap_or(0);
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
                        if let Some(key) = &topic_key { remember("initiative", key); }
                        if event.kind == "affection" { affection_count += 1; }
                        last_notice = now;
                        if crate::affection::resets_contact(event.kind) { last_contact = now; }
                        if event.discretionary() { last_discretionary = Some(now); }
                        remember("decision", &format!("{}:show", event.kind));
                        window = Some((event, child));
                    }
                }
            }
        }
        thread::sleep(Duration::from_secs(10));
    }
}

/// Send a bounded conversation to the configured model.
pub fn model_request(messages: Vec<Value>) -> Result<String, String> {
    model_request_with_timeout(messages, 120)
}

pub fn model_request_with_timeout(messages: Vec<Value>, timeout: u64) -> Result<String, String> {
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
    let (endpoint, request) = match protocol.as_str() {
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
    let mut command = Command::new("curl");
    command.args(["--fail-with-body", "--silent", "--show-error", "--max-time", &timeout.to_string(), "--header", "Content-Type: application/json", "--data-binary", "@-"]);
    if let Some(key) = setting("ANIMA_LLM_KEY", "api_key") {
        // Keep the credential out of curl’s command-line arguments.
        if key.contains(['\r','\n']) { return Err("无效的 API Key".into()); }
        command.env("ANIMA_LLM_KEY", key);
        command.args(["--variable", "%ANIMA_LLM_KEY", "--expand-header", "Authorization: Bearer {{ANIMA_LLM_KEY}}"]);
    }
    command.args(["--", &endpoint]);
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
    let response: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("模型接口未返回有效 JSON，请检查 url 和 wire_api：{error}"))?;
    if protocol == "responses" {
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
