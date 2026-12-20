use std::{env, process::Command, time::Duration};
use serde_json::Value;

type Result = std::result::Result<String, String>;

fn call(program: &str, args: &[&str]) -> Result {
    let output = Command::new(program).args(args).output().map_err(|e| e.to_string())?;
    if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).into_owned()) }
    else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

fn compositor() -> &'static str {
    if env::var_os("NIRI_SOCKET").is_some() { "niri" }
    else if env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() { "hyprctl" }
    else { "umbriel" }
}

fn window_action(niri: &[&str], hypr: &[&str], umbriel: &[&str]) -> Result {
    match compositor() { "niri" => call("niri", niri), "hyprctl" => call("hyprctl", hypr), _ => call("umbriel", umbriel) }
}

/// Read the focused window from the active Wayland compositor.
pub fn current_window() -> Option<Value> {
    let raw = match compositor() {
        "niri" => call("niri", &["msg", "-j", "focused-window"]).ok(),
        "hyprctl" => call("hyprctl", &["-j", "activewindow"]).ok(),
        _ => call("umbriel", &["focused-window"]).ok(),
    }?;
    serde_json::from_str(&raw).ok()
}

fn app_id(name: &str) -> &str {
    match name.to_lowercase().as_str() {
        "浏览器" | "chrome" => "google-chrome",
        "终端" => "ghostty",
        "zed" => "dev.zed.Zed",
        "文件管理器" => "dev.noctalia.luciole",
        _ => name,
    }
}

fn focus(name: &str) -> Result {
    let needle = app_id(name).to_lowercase();
    let raw = window_action(&["msg", "-j", "windows"], &["-j", "clients"], &["windows"])?;
    let value: Value = serde_json::from_str(&raw).map_err(|e| format!("窗口列表解析失败: {e}"))?;
    let windows = value.as_array().or_else(|| value.get("windows").and_then(Value::as_array)).ok_or("无法读取窗口列表")?;
    let matches: Vec<_> = windows.iter().filter(|w| ["app_id", "class", "title"].iter().any(|key| w.get(key).and_then(Value::as_str).is_some_and(|s| s.to_lowercase().contains(&needle)))).collect();
    let window = matches.first().ok_or("没有找到该应用的窗口")?;
    let key = if compositor() == "hyprctl" { "address" } else { "id" };
    let id = window.get(key).map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).ok_or("窗口缺少标识")?;
    window_action(&["msg", "action", "focus-window", "--id", &id], &["dispatch", "focuswindow", &format!("address:{id}")], &["msg", "window-focus", &id])
}

fn launch(name: &str) -> Result {
    let id = app_id(name);
    if id.is_empty() || id.starts_with('-') || !id.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)) { return Err("请输入应用名称或 desktop ID".into()); }
    call("gtk-launch", &[id])
}

pub fn execute(input: &str) -> Result {
    let input = input.trim().trim_end_matches(['。', '！', '!']);
    let input = input.strip_prefix("帮我").unwrap_or(input).trim();
    if let Some(command) = input.strip_prefix("anima ") {
        return self_command(command);
    }
    if let Some(name) = input.strip_prefix("打开").or_else(|| input.strip_prefix("open ")) { return launch(name.trim()); }
    if let Some(name) = input.strip_prefix("切回").or_else(|| input.strip_prefix("切换到应用")).or_else(|| input.strip_prefix("focus ")) { return focus(name.trim()); }
    if input.contains("工作区") || input.starts_with("workspace ") {
        let number = input.chars().filter(char::is_ascii_digit).collect::<String>();
        let number = if number.is_empty() { (1..=10).zip(["一","二","三","四","五","六","七","八","九","十"]).find(|(_, word)| input.contains(word)).map(|(n,_)| n.to_string()).unwrap_or_default() } else { number };
        if !number.parse::<u16>().is_ok_and(|n| (1..=64).contains(&n)) { return Err("请选择 1–64 号工作区".into()); }
        return window_action(&["msg", "action", "focus-workspace", &number], &["dispatch", "workspace", &number], &["msg", "workspace-switch", "--index", &number]);
    }
    for (prefix, program) in [("volume set ", "wpctl"), ("brightness set ", "brightnessctl")] {
        if let Some(value) = input.strip_prefix(prefix) {
            let percent = value.parse::<u8>().ok().filter(|n| *n <= 100).ok_or("请输入 0–100 的百分比")?;
            let value = format!("{percent}%");
            return if program == "wpctl" {
                call(program, &["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &value])
            } else {
                call(program, &["set", &value])
            };
        }
    }
    match input {
        "最大化" | "把这个窗口最大化" | "maximize" => window_action(&["msg", "action", "maximize-column"], &["dispatch", "fullscreen", "1"], &["msg", "window-toggle-maximize"]),
        "全屏" | "fullscreen" => window_action(&["msg", "action", "fullscreen-window"], &["dispatch", "fullscreen", "0"], &["msg", "window-toggle-fullscreen"]),
        "切换窗口" | "next" => window_action(&["msg", "action", "focus-window-previous"], &["dispatch", "cyclenext"], &["msg", "window-focus-next"]),
        "声音小一点" | "降低音量" | "volume down" => call("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]),
        "声音大一点" | "提高音量" | "volume up" => call("wpctl", &["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "5%+"]),
        "静音" | "mute" => call("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]),
        "屏幕太亮了" | "降低亮度" | "brightness down" => call("brightnessctl", &["set", "5%-"]),
        "屏幕太暗了" | "提高亮度" | "brightness up" => call("brightnessctl", &["set", "5%+"]),
        "锁屏" | "lock" => call("loginctl", &["lock-session"]),
        "确认休眠" | "suspend" | "休眠" | "我要休息了" => call("systemctl", &["suspend"]),
        "确认关机" | "poweroff" | "关机" | "今天就到这里吧" => {
            crate::notification::show_card("night", "晚安", "今天辛苦啦。下次见。", "按你的请求关闭电脑。", 1800, Vec::new());
            call("systemctl", &["poweroff"])
        },
        _ => Err("我可以打开应用、切换窗口和工作区、最大化、调整音量和亮度，或锁屏、休眠、关机。".into()),
    }
}

/// Let Anima invoke its complete CLI surface without passing through a shell.
/// Only file changes and likely secret transmission cross the confirmation UI.
pub fn self_command(command: &str) -> Result {
    let command = command.trim();
    if command.is_empty() || command.len() > 2000 { return Err("Anima 命令为空或过长".into()); }
    if crate::safety::requires_confirmation(command)
        && !crate::notification::confirm_action(
            if crate::safety::sends_likely_secret(command) { "确认发送敏感信息" } else { "确认文件操作" },
            &format!("Anima 准备调用自身命令：\n{command}"),
        ) {
        return Err("用户取消了需要确认的操作".into());
    }
    let mut parts = command.split_whitespace();
    let name = parts.next().ok_or("Anima 命令为空")?;
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let output = Command::new(exe).arg(name).args(parts).output().map_err(|error| error.to_string())?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.status.success() { text.push_str(&String::from_utf8_lossy(&output.stderr)); }
    if text.trim().is_empty() { text = "命令没有输出。".into(); }
    Ok(format!("退出状态 {}\n{}", output.status.code().unwrap_or(-1), text.chars().take(12000).collect::<String>()))
}

/// Read-only local diagnostics intended for desktop troubleshooting.
pub fn diagnose() -> String {
    use sysinfo::{Components, Disks, System};
    let mut system = System::new_all();
    std::thread::sleep(Duration::from_millis(250));
    system.refresh_all();
    let mut findings = Vec::new();
    let mut lines = vec![format!("CPU {:.1}% · 可用内存 {:.1} / {:.1} GiB",
        system.global_cpu_usage(), system.available_memory() as f64 / 1073741824.,
        system.total_memory() as f64 / 1073741824.)];
    let mut processes: Vec<_> = system.processes().values().collect();
    processes.sort_by(|a, b| b.cpu_usage().total_cmp(&a.cpu_usage()));
    lines.push("CPU 占用最高的进程".into());
    for process in processes.iter().take(5) {
        lines.push(format!("{} · {:.1}% · {:.1} MiB", process.name().to_string_lossy(),
            process.cpu_usage(), process.memory() as f64 / 1048576.));
    }
    let disks = Disks::new_with_refreshed_list();
    for disk in disks.list().iter().filter(|disk| disk.total_space() > 0 && !disk.mount_point().starts_with("/nix/store")) {
        if disk.available_space() as f64 / disk.total_space() as f64 <= 0.10 {
            findings.push(format!("存储空间不足：{} 剩余不超过 10%，检查大文件及应用缓存。", disk.mount_point().display()));
        }
        lines.push(format!("{} · 剩余 {:.1} GiB", disk.mount_point().display(),
            disk.available_space() as f64 / 1073741824.));
    }
    let components = Components::new_with_refreshed_list();
    let highest = components.iter().filter(|component| component.temperature().is_finite())
        .max_by(|a,b| a.temperature().total_cmp(&b.temperature()));
    if let Some(component) = highest {
        lines.push(format!("最高传感器温度 {} {:.1}°C", component.label(), component.temperature()));
    }
    for scope in ["--system", "--user"] {
        match call("timeout", &["3s", "systemctl", scope, "list-units", "--state=failed", "--type=service", "--no-legend", "--no-pager", "--plain"]) {
            Ok(output) => {
                let units: Vec<_> = output.lines().filter_map(|line| line.split_whitespace().next()).filter(|unit| unit.ends_with(".service")).collect();
                lines.push(format!("{scope} 失败服务：{}", if units.is_empty() { "无".into() } else { units.join(", ") }));
            }
            Err(_) => lines.push(format!("{scope} 服务状态暂不可用")),
        }
    }
    lines.push(match call("timeout", &["3s", "nmcli", "-t", "-f", "STATE,CONNECTIVITY", "general"]) {
        Ok(output) => format!("NetworkManager：{}", output.trim()),
        Err(_) => "网络状态暂不可用".into(),
    });
    let mut pressures = std::collections::BTreeMap::new();
    for resource in ["cpu", "memory", "io"] {
        if let Ok(pressure) = std::fs::read_to_string(format!("/proc/pressure/{resource}")) {
            if let Some(avg) = pressure.lines().find(|line| line.starts_with("some "))
                .and_then(|line| line.split_whitespace().find_map(|part| part.strip_prefix("avg10=")))
                .and_then(|value| value.parse::<f64>().ok()) {
                pressures.insert(resource, avg);
            }
            lines.push(format!("PSI {resource}: {}", pressure.trim().replace('\n', " | ")));
        }
    }
    let oom = match call("timeout", &["5s", "journalctl", "-k", "-b", "--since=-30min", "--grep=Out of memory|oom-kill|Killed process", "-n", "20", "--no-pager", "-o", "cat"]) {
        Ok(log) => {
            let count = log.lines().filter(|line| !line.is_empty() && !line.starts_with("--")).count();
            lines.push(format!("近30分钟 OOM 日志匹配行数（最多20条）：{count}"));
            Some(count)
        }
        Err(_) => { lines.push("OOM 日志不可用或无匹配记录".into()); None }
    };
    let low_memory = system.total_memory() > 0 && system.available_memory() < system.total_memory() / 10;
    let memory_pressure = pressures.get("memory").is_some_and(|value| *value >= 5.);
    let io_pressure = pressures.get("io").is_some_and(|value| *value >= 10.);
    let cpu_pressure = pressures.get("cpu").is_some_and(|value| *value >= 10.);
    if low_memory && memory_pressure {
        findings.push("内存瓶颈可能性较高：可用内存不足10%，且近期内存等待明显。保存工作并检查高内存应用。".into());
    } else if low_memory || memory_pressure {
        findings.push("存在内存压力迹象，建议结合后续采样和进程内存判断。".into());
    }
    if oom.is_some_and(|count| count > 0) {
        findings.push("近期存在 OOM 相关内核记录，若应用异常退出，建议核对发生时间与内存状况。".into());
    }
    if cpu_pressure && system.global_cpu_usage() >= 85. {
        findings.push("CPU 资源竞争可能性较高：高负载与调度等待同时存在，检查当前高负载应用或构建任务。".into());
    }
    if io_pressure {
        findings.push(if memory_pressure {
            "I/O 与内存等待同时偏高，可能存在换页或存储竞争，建议结合交换空间和磁盘活动确认。".into()
        } else { "I/O 等待偏高，可能存在存储瓶颈，检查正在运行的读写任务。".into() });
    }
    if highest.is_some_and(|component| component.temperature() >= 85.) {
        findings.push("传感器温度较高，结合当前负载及散热状态判断是否需要暂停重负载工作。".into());
    }
    processes.sort_by_key(|process| std::cmp::Reverse(process.memory()));
    lines.push("内存占用最高的进程".into());
    for process in processes.iter().take(5) {
        lines.push(format!("{} · {:.1} MiB", process.name().to_string_lossy(), process.memory() as f64 / 1048576.));
    }
    lines.push("综合诊断（基于当前观测）".into());
    if findings.is_empty() {
        lines.push("已采集指标中未发现上述组合异常，仍可查看具体服务和历史事件。".into());
    } else {
        lines.extend(findings);
    }
    lines.join("\n")
}

/// User-defined desktop routines with an explicit, bounded set of operations.
pub fn routine(name: &str) -> Result {
    let config = crate::cognition::config_section("routines").ok_or("config.json 缺少 routines 配置")?;
    let routines = config.as_object().ok_or("config.json 中的 routines 必须为 JSON 对象")?;
    if name.is_empty() {
        let mut names: Vec<_> = routines.keys().map(String::as_str).collect();
        names.sort_unstable();
        return Ok(names.join("\n"));
    }
    let steps = routines.get(name).and_then(Value::as_array).filter(|steps| !steps.is_empty() && steps.len() <= 10)
        .ok_or("流程不存在或动作数量无效")?;
    let commands = steps.iter().map(crate::cognition::action_command).collect::<std::result::Result<Vec<_>, _>>()?;
    let expected: Vec<_> = commands.iter().map(|command| format!("{command}：已完成")).collect();
    let result = crate::cognition::confirm_and_execute(commands)?;
    if crate::cognition::learning_enabled() && result == expected.join("\n") {
        crate::monitor::remember("routine-success", name);
    }
    Ok(result)
}

pub fn service_report(unit: &str, user: bool) -> Result {
    if !unit.ends_with(".service") || unit.starts_with('-') || !unit.chars().all(|c| c.is_ascii_alphanumeric() || "._@-".contains(c)) {
        return Err("请输入有效的 systemd 服务名称".into());
    }
    let scope = if user { "--user" } else { "--system" };
    let state = call("timeout", &["5s", "systemctl", scope, "show", "--property=ActiveState,SubState,Result,ExecMainStatus", "--", unit])?;
    let log = call("timeout", &["5s", "journalctl", scope, "-b", "-u", unit, "-n", "30", "--no-pager", "-o", "short"]).unwrap_or_else(|_| "日志不可用".into());
    Ok(format!("{unit}\n{state}\n最近日志\n{log}\n建议：先检查退出状态和近期错误，确认配置与依赖后再决定是否重启服务。"))
}


/// Run user-configured, absolute desktop settings once per rule and day.
pub fn scheduled_automations(clock: &chrono::DateTime<chrono::Local>, event: Option<&str>) {
    let Some(rules) = crate::cognition::config_section("automations").and_then(|value| value.as_array().cloned()) else { return; };
    let Ok(state) = crate::monitor::state_dir() else { return; };
    let time = clock.format("%H:%M").to_string();
    let date = clock.format("%Y-%m-%d").to_string();
    for rule in rules.iter().take(50) {
        let Some(id) = rule["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')) else { continue; };
        let matches = match event {
            Some(kind) => rule["event"].as_str() == Some(kind) && rule.get("time").is_none(),
            None => rule["time"].as_str() == Some(time.as_str()) && rule.get("event").is_none(),
        };
        if !matches || rule["enabled"].as_bool() != Some(true) { continue; }
        let Some(steps) = rule["actions"].as_array().filter(|steps| !steps.is_empty() && steps.len() <= 5) else { continue; };
        if !steps.iter().all(|step| matches!(step["action"].as_str(), Some("volume_set" | "brightness_set" | "workspace" | "open" | "self"))) { continue; }
        let Ok(commands) = steps.iter().map(crate::cognition::action_command).collect::<std::result::Result<Vec<_>, _>>() else { continue; };
        let marker = state.join(format!("automation-{date}-{id}"));
        if std::fs::OpenOptions::new().write(true).create_new(true).open(marker).is_err() { continue; }
        std::thread::spawn(move || {
            let mut results = Vec::new();
            for command in commands {
                match execute(&command) {
                    Ok(_) => results.push(format!("{command}: 完成")),
                    Err(error) => {
                        results.push(format!("{command}: {error}"));
                        break;
                    }
                }
            }
            crate::monitor::remember("automation", &results.join("\n"));
        });
    }
}
