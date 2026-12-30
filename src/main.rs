mod codex;
mod search;
mod actions;
mod affection;
mod initiative;
mod bus;
mod cognition;
mod calendar;
mod companion;
mod monitor;
mod memory;
mod notification;
mod weather;
mod language;
mod safety;

use std::{env, process::{Command, ExitCode}};

// GPUI's Linux rasterizer uses the default axes of variable fonts, which
// can give Noto CJK hairline strokes even when a heavier weight is requested.
fn ui_font(window: &gpui::Window) -> &'static str {
    static FAMILY: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    FAMILY.get_or_init(|| {
        let names = window.text_system().all_font_names();
        ["Sarasa UI SC", "Sarasa Gothic SC"]
            .into_iter()
            .find(|family| names.iter().any(|name| name == family))
            .unwrap_or("Noto Sans CJK SC")
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("search") => if let Err(error) = search::open() { eprintln!("Anima search: {error}"); return ExitCode::FAILURE; },
        Some("watch-notifications") => if let Err(error) = search::watch_notifications() { eprintln!("Anima notification history: {error}"); return ExitCode::FAILURE; },
        Some("weather") => match weather::query(&args[1..].join(" ")) {
            Ok(report) => println!("{report}"),
            Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("schedule-status") => match monitor::schedule_status() {
            Ok(status) => println!("{}", serde_json::to_string_pretty(&status).unwrap()),
            Err(error) => { eprintln!("暂无调度状态，请确认新版后台已启动：{error}"); return ExitCode::FAILURE; }
        },
        Some("presence") => match monitor::presence_status() {
            Ok(status) => println!("{}", serde_json::to_string_pretty(&status).unwrap()),
            Err(error) => { eprintln!("暂无 presence 状态，请先启动 anima daemon：{error}"); return ExitCode::FAILURE; }
        },
        Some("confirm-action") => {
            let Ok((title, body)) = serde_json::from_reader::<_, (String, String)>(std::io::stdin().lock()) else {
                return ExitCode::FAILURE;
            };
            if !notification::confirmation_dialog(&title, &body) { return ExitCode::FAILURE; }
        }
        Some("reply") => companion::open(args.get(1).cloned()),
        Some("initiative") => {
            let preview = initiative::current(None).map(|topic| serde_json::json!({
                "source":topic.source, "question":topic.question
            }));
            println!("{}", serde_json::json!({"candidate":preview}));
        },
        Some("context") => println!("{}", serde_json::to_string_pretty(&cognition::recent_context()).unwrap_or_default()),
        Some("diagnose") if args.len() >= 2 => match actions::service_report(&args[1], args.get(2).is_some_and(|v| v == "--user")) {
            Ok(report) => println!("{report}"),
            Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("diagnose") => println!("{}", actions::diagnose()),
        Some("routine") => match actions::routine(&args[1..].join(" ")) {
            Ok(result) => println!("{result}"),
            Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("daemon") => monitor::run(),
        Some("event-popup" | "topic-popup") if args.len() >= 6 => {
            monitor::remember("emotion", &args[2]);
            let body = if args[0] == "topic-popup" {
                args[4].clone()
            } else { cognition::notification_body(&args[1], &args[4]) };
            if let Err(error) = memory::append_notification(&args[1], &args[3], &body) {
                eprintln!("Anima notification history: {error}");
            }
            return ExitCode::from(notification::show_card(&args[2], &args[3], &body, &args[5], 18000, args[6..].to_vec()) as u8);
        },
        Some("companion") if args.len() >= 5 => return ExitCode::from(notification::show_card(&args[1], &args[2], &args[3], &args[4], 18000, args[5..].to_vec()) as u8),
        Some("run") if args.len() > 1 => {
            let requested = format!("run {}", args[1..].join(" "));
            if safety::requires_confirmation(&requested)
                && !notification::confirm_action(
                    if safety::sends_likely_secret(&requested) { "确认发送敏感信息" } else { "确认文件操作" },
                    &format!("Anima 准备运行：\n{}", args[1..].join(" ")),
                ) {
                eprintln!("已取消需要确认的操作");
                return ExitCode::FAILURE;
            }
            let source = if env::var_os("ZED_WORKTREE_ROOT").is_some() { "Zed" } else { "终端" };
            let label = crate::initiative::task_name(&args[1]);
            monitor::remember("task-started", &format!("{source} · {label}"));
            let started = std::time::Instant::now();
            let status = match Command::new(&args[1]).args(&args[2..]).status() {
                Ok(status) => status,
                Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
            };
            let task = format!("{source} · {label} · 耗时 {} 秒", started.elapsed().as_secs());
            let (kind, mood, title, body) = if status.success() {
                ("done", "joy", "做到了！", "任务顺利结束啦。辛苦了。")
            } else {
                ("failed", "care", "慢慢来", "任务遇到了一点困难。我们可以再试一次。")
            };
            monitor::remember(kind, &task);
            let _ = Command::new(env::current_exe().unwrap()).args(["show", mood, title, body, &task]).spawn();
            return ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8);
        },
        Some("chat") if args.len() > 1 => match cognition::chat(&args[1..].join(" ")) {
            Ok(answer) => { println!("{answer}"); notification::show("calm", "我在", &answer, "模型回复"); },
            Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("chat-reset") => if let Err(error) = cognition::reset() { eprintln!("{error}"); return ExitCode::FAILURE; },
        Some("semantic") if args.len() > 1 => match memory::semantic_search(&args[1..].join(" "), 8) {
            Ok(entries) => for (id, entry) in entries { println!("{id}  {}", entry["text"]); },
            Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("codex-approve") if args.len() == 1 => codex::approve(),
        Some("codex-notify") if args.len() == 2 => {
            if let Err(error) = memory::codex_notify(&args[1]) { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("habits") => println!("{}", memory::habits()),
        Some("goals") => {
            for goal in memory::goals(args.get(1).is_some_and(|value| value == "--all")) {
                println!("[{}] {}", goal["status"].as_str().unwrap_or("active"), goal["text"].as_str().unwrap_or(""));
            }
        },
        Some("preferences") => {
            for preference in memory::preferences() { println!("{}", preference["text"].as_str().unwrap_or("")); }
        },
        Some("preference") if args.len() >= 3 && args[1] == "add" => {
            if let Err(error) = memory::add_preference(&args[2..].join(" ")) { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("feedback-summary") => println!("{}", memory::feedback_summary()),
        Some("goal") if args.len() >= 3 && args[1] == "add" => {
            if let Err(error) = memory::add_goal(&args[2..].join(" ")) { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("goal") if args.len() >= 3 && args[1] == "done" => {
            if let Err(error) = memory::complete_goal(&args[2..].join(" ")) { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("suggestions") => {
            let suggestions = memory::routine_suggestions();
            println!("{}", serde_json::to_string_pretty(&suggestions).unwrap_or_default());
        },
        Some("memories") => memory::open_window(),
        Some("memory") => {
            let result = match args.get(1).map(String::as_str) {
                Some("edit") if args.len() >= 4 => memory::change(&args[2], Some(&args[3..].join(" "))),
                Some("delete") if args.len() == 3 => memory::change(&args[2], None),
                Some("add") if args.len() >= 3 => memory::append("note", &args[2..].join(" ")),
                _ => {
                    let query = args[1..].join(" ");
                    for (id, entry) in memory::search(&query, 100) { println!("{id}  {}  {}  {}", entry["time"], entry["kind"], entry["text"]); }
                    Ok(())
                }
            };
            if let Err(error) = result { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("event") if args.len() >= 4 => {
            if let Err(error) = memory::event(&args[1], &args[2], &args[3..].join(" ")) { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("recall") => println!("{}", cognition::recall(&args[1..].join(" "))),
        Some("plan") if args.len() > 1 => match cognition::plan(&args[1..].join(" ")) {
            Ok(result) => { println!("{result}"); },
            Err(error) => { eprintln!("{error}"); return ExitCode::FAILURE; }
        },
        Some("task-result") if args.len() == 4 => {
            let status = args[2].parse::<i32>().unwrap_or(1);
            let seconds = args[3].parse::<u64>().unwrap_or(0);
            let task = format!("{} · 耗时 {seconds} 秒", initiative::task_name(&args[1]));
            let (kind, mood, title, body) = if status == 0 {
                ("done", "joy", "做到了！", "任务顺利结束啦，辛苦了。")
            } else {
                ("failed", "care", "慢慢来", "任务遇到了一点困难，我们可以再试一次。")
            };
            monitor::remember(kind, &task);
            if seconds >= 3 {
                notification::show(mood, title, body, &format!("{task}，退出状态 {status}"));
            }
        },
        Some("review") => notification::show("joy", "今天的共同记忆", &monitor::review(), "本地任务记录"),
        Some("failed") if args.len() > 1 => {
            monitor::remember("failed", &args[1..].join(" "));
            notification::show("care", "慢慢来", "这次没有成功。先喘口气，我们可以再试一次。", &args[1..].join(" "));
        },
        Some("notifications") => if let Err(error) = bus::run() { eprintln!("Anima: {error}"); return ExitCode::FAILURE; },
        Some("popup") if args.len() >= 6 => return ExitCode::from(notification::popup(&args[1], &args[2], &args[3], &args[4], args[5].parse().unwrap_or(8000), args[6..].to_vec()) as u8),
        Some("ask") if args.len() > 1 => match cognition::chat(&args[1..].join(" ")) {
            Ok(answer) => { println!("{answer}"); notification::show("calm", "我在", &answer, "Anima 对话"); },
            Err(error) => { notification::show("care", "我们再确认一下", &error, "Anima"); return ExitCode::FAILURE; }
        },
        Some("show") if args.len() == 5 => notification::show(&args[1], &args[2], &args[3], &args[4]),
        Some("done") if args.len() > 1 => {
            let task = args[1..].join(" ");
            monitor::remember("done", &task);
            notification::show("joy", "做到了！", &format!("{task}。辛苦啦，给自己一点掌声吧。"), "任务完成");
        },
        Some("demo") => notification::show("care", "该歇一会儿啦", "今天也很努力呢。起来喝杯水，放松一下肩膀吧。", "专注陪伴"),
        _ => {
            eprintln!("用法: anima search | codex-approve | daemon | presence | demo | review | weather [城市名或编码] [--forecast] | run <程序> [参数] | chat <消息> | chat-reset | recall [关键词] | plan <桌面目标> | diagnose | habits | suggestions | routine [名称] | done <任务> | failed <任务> | ask <指令> | show <情绪> <标题> <正文> <指标>");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
