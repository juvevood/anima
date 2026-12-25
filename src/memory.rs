use chrono::{Local, Timelike};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, fs::{self, File, OpenOptions}, io::{self, Write}, os::unix::fs::OpenOptionsExt, path::PathBuf};

fn locked() -> io::Result<(PathBuf, File)> {
    let dir = crate::monitor::state_dir()?;
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(dir.join("memory.lock"))?;
    lock.lock()?;
    Ok((dir.join("memory.jsonl"), lock))
}

pub fn append(kind: &str, text: &str) -> io::Result<()> {
    let (path, _lock) = locked()?;
    let mut file = OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    let record = json!({"time":Local::now().to_rfc3339(),"kind":kind,"text":text});
    writeln!(file, "{record}")
}

pub fn append_notification(kind: &str, title: &str, body: &str) -> io::Result<()> {
    let (path, _lock) = locked()?;
    let mut file = OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    let record = json!({"time":Local::now().to_rfc3339(),"kind":"notification","notification_kind":kind,"title":title,"text":body});
    writeln!(file, "{record}")
}

fn read(path: &PathBuf) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn id(line: &str, occurrence: usize) -> String {
    // FNV-1a is stable across runs, including legacy JSONL records.
    let hash = line.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3));
    format!("{hash:016x}-{occurrence}")
}

fn records(lines: &[String]) -> Vec<(usize, String, Value)> {
    let mut occurrences = HashMap::new();
    lines.iter().enumerate().filter_map(|(index, line)| {
        let entry = serde_json::from_str::<Value>(line).ok()?;
        let occurrence = occurrences.entry(line).or_insert(0);
        *occurrence += 1;
        Some((index, id(line, *occurrence), entry))
    }).collect()
}

pub fn list() -> io::Result<Vec<(String, Value)>> {
    let (path, _lock) = locked()?;
    Ok(records(&read(&path)?).into_iter().map(|(_, id, entry)| (id, entry)).collect())
}

fn tokens(text: &str) -> HashSet<String> {
    let lower = text.to_lowercase();
    let mut result: HashSet<_> = lower.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty()).map(str::to_owned).collect();
    let chars: Vec<_> = lower.chars().collect();
    for pair in chars.windows(2) {
        if pair.iter().all(|c| ('\u{3400}'..='\u{9fff}').contains(c)) {
            result.insert(pair.iter().collect());
        }
    }
    for (concept, aliases) in [
        ("build", &["构建","编译","build","cargo","nix"][..]),
        ("test", &["测试","test","pytest","检查"][..]),
        ("rest", &["休息","疲惫","累","break","rest"][..]),
        ("failure", &["失败","报错","failed","error"][..]),
        ("success", &["成功","完成","done","success"][..]),
    ] {
        if aliases.iter().any(|alias| lower.contains(alias)) { result.insert(concept.into()); }
    }
    result
}

pub fn search(query: &str, limit: usize) -> Vec<(String, Value)> {
    let query_tokens = tokens(query);
    let lower_query = query.to_lowercase();
    let mut ranked: Vec<_> = list().unwrap_or_default().into_iter().enumerate().filter_map(|(index, (id, entry))| {
        let text = format!("{} {}", entry["kind"].as_str().unwrap_or(""), entry["text"].as_str().unwrap_or(""));
        let score = if query.trim().is_empty() { 1 } else {
            tokens(&text).intersection(&query_tokens).count() + if text.to_lowercase().contains(&lower_query) { 8 } else { 0 }
        };
        (score > 0).then_some((score, index, id, entry))
    }).collect();
    ranked.sort_by_key(|(score, index, _, _)| std::cmp::Reverse((*score,*index)));
    ranked.into_iter().take(limit).map(|(_,_,id,entry)| (id,entry)).collect()
}

pub fn change(record_id: &str, replacement: Option<&str>) -> io::Result<()> {
    let (path, _lock) = locked()?;
    let mut lines = read(&path)?;
    let (index, _, mut entry) = records(&lines).into_iter().find(|(_, id, _)| id == record_id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "记忆记录不存在或已改变"))?;
    if let Some(text) = replacement {
        entry["text"] = json!(text);
        lines[index] = entry.to_string();
    } else { lines.remove(index); }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
    let result = (|| -> io::Result<()> {
        for line in lines { writeln!(file, "{line}")?; }
        file.sync_all()?;
        fs::rename(&temp, &path)
    })();
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

pub fn focus_preference() -> u64 {
    let since = Local::now() - chrono::Duration::days(30);
    let choices: Vec<_> = list().unwrap_or_default().into_iter().rev()
        .filter_map(|(_, entry)| {
            let time = chrono::DateTime::parse_from_rfc3339(entry["time"].as_str()?).ok()?;
            if time < since || entry["kind"] != "feedback" { return None; }
            let text = entry["text"].as_str()?;
            matches!(text, "break:10" | "break:11").then(|| text.to_owned())
        }).take(20).collect();
    if choices.len() < 3 { return 3600; }
    let delayed = choices.iter().filter(|text| *text == "break:11").count();
    if delayed * 3 >= choices.len() * 2 { 4800 }
    else if delayed * 3 <= choices.len() { 3600 }
    else { 4200 }
}

pub fn goals(include_done: bool) -> Vec<Value> {
    list().unwrap_or_default().into_iter().rev().filter_map(|(_, entry)| {
        (entry["kind"] == "goal" && (include_done || entry["status"].as_str() != Some("done"))).then_some(entry)
    }).collect()
}

pub fn add_goal(text: &str) -> io::Result<()> {
    let (path, _lock) = locked()?;
    let mut file = OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
    let record = json!({"time":Local::now().to_rfc3339(),"kind":"goal","status":"active","text":text.chars().take(500).collect::<String>()});
    writeln!(file, "{record}")
}

pub fn complete_goal(query: &str) -> io::Result<()> {
    mark_goal(query, false)
}

pub fn complete_exact_goal(query: &str) -> io::Result<()> {
    mark_goal(query, true)
}

fn mark_goal(query: &str, exact: bool) -> io::Result<()> {
    let (path, _lock) = locked()?;
    let mut lines = read(&path)?;
    let (index, _, mut entry) = records(&lines).into_iter().find(|(_, _, entry)| {
        entry["kind"] == "goal" && entry["status"] != "done" && entry["text"].as_str()
            .is_some_and(|text| if exact { text == query } else { text.contains(query) })
    }).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "没有找到匹配的目标"))?;
    entry["status"] = json!("done");
    entry["completed_at"] = json!(Local::now().to_rfc3339());
    lines[index] = entry.to_string();
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
    for line in lines { writeln!(file, "{line}")?; }
    file.sync_all()?;
    fs::rename(temp, path)
}

pub fn preferences() -> Vec<Value> {
    list().unwrap_or_default().into_iter().rev().filter_map(|(_, entry)| {
        (entry["kind"] == "preference").then_some(entry)
    }).take(20).collect()
}

pub fn add_preference(text: &str) -> io::Result<()> {
    append("preference", &text.chars().take(500).collect::<String>())
}

pub fn feedback_summary() -> Value {
    let mut accepted = 0_u64;
    let mut deferred = 0_u64;
    let mut dismissed = 0_u64;
    for (_, entry) in list().unwrap_or_default() {
        if entry["kind"] != "feedback" { continue; }
        match entry["text"].as_str().and_then(|text| text.rsplit(':').next()) {
            Some("10") => accepted += 1,
            Some("11") => deferred += 1,
            Some("2") => dismissed += 1,
            _ => {}
        }
    }
    json!({"accepted":accepted,"deferred":deferred,"dismissed":dismissed})
}

/// Learn from explicit successful routine executions on distinct days.
pub fn routine_suggestions() -> Vec<Value> {
    if !crate::cognition::learning_enabled() { return Vec::new(); }
    let since = Local::now() - chrono::Duration::days(30);
    let mut groups: HashMap<(String, u32), HashSet<chrono::NaiveDate>> = HashMap::new();
    for (_, entry) in list().unwrap_or_default() {
        if entry["kind"] != "routine-success" { continue; }
        let Some(time) = entry["time"].as_str().and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok()) else { continue; };
        let time = time.with_timezone(&Local);
        if time < since { continue; }
        let Some(name) = entry["text"].as_str() else { continue; };
        groups.entry((name.to_owned(), time.hour() * 4 + time.minute() / 15)).or_default().insert(time.date_naive());
    }
    let config = crate::cognition::config_section("routines").unwrap_or_default();
    let mut suggestions = Vec::new();
    for ((name, slot), days) in groups {
        if days.len() < 3 { continue; }
        let Some(steps) = config.get(&name).and_then(Value::as_array) else { continue; };
        if steps.is_empty() || steps.len() > 5 || !steps.iter().all(|step| {
            matches!(step["action"].as_str(), Some("open" | "workspace" | "volume_set" | "brightness_set"))
                && crate::cognition::action_command(step).is_ok()
        }) { continue; }
        let hash = id(&name, 1);
        suggestions.push(json!({
            "routine":name, "days":days.len(),
            "rule":{"id":format!("learned-{hash}-{slot}"),"enabled":false,"time":format!("{:02}:{:02}", slot / 4, slot % 4 * 15),"actions":steps}
        }));
    }
    suggestions.sort_by(|a,b| b["days"].as_u64().cmp(&a["days"].as_u64())
        .then_with(|| a["routine"].as_str().cmp(&b["routine"].as_str()))
        .then_with(|| a["rule"]["time"].as_str().cmp(&b["rule"]["time"].as_str())));
    suggestions
}

pub fn habits() -> String {
    let since = Local::now() - chrono::Duration::days(7);
    let mut done = 0;
    let mut failed = 0;
    let mut focus = 0_u64;
    let mut active_hours = [0_u64; 24];
    for (_, entry) in list().unwrap_or_default() {
        let Some(time) = entry["time"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) else { continue; };
        if time.with_timezone(&Local) < since { continue; }
        match entry["kind"].as_str() {
            Some("done") => done += 1,
            Some("failed") => failed += 1,
            Some("focus") => if let Some(seconds) = entry["text"].as_str().and_then(|s| s.parse::<u64>().ok()) {
                focus += seconds;
                active_hours[time.with_timezone(&Local).hour() as usize] += seconds;
            },
            _ => {}
        }
    }
    let peak = active_hours.iter().enumerate().max_by_key(|(_, seconds)| *seconds).filter(|(_, seconds)| **seconds > 0)
        .map(|(hour, _)| format!("{hour:02}:00")).unwrap_or_else(|| "暂无数据".into());
    format!("最近七天\n完成任务 {done} 项 · 未完成 {failed} 项\n记录活跃时间 {} 分钟\n最活跃时段 {peak}\n当前专注提醒间隔 {} 分钟\n重复桌面流程建议 {} 项", focus / 60, crate::cognition::focus_seconds(focus_preference()) / 60, routine_suggestions().len())
}

pub fn event(source: &str, outcome: &str, label: &str) -> io::Result<()> {
    let kind = match outcome { "completed" => "done", "failed" => "failed", "started" => "task-started",
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "事件应为 started、completed 或 failed")) };
    let text = format!("{} · {}", source.chars().take(60).collect::<String>(), label.chars().take(300).collect::<String>());
    append(kind, &text)
}

pub fn open_window() {
    use gpui::{App, Bounds, Context, FontWeight, Size, Window, WindowBounds, WindowOptions, FocusHandle, KeyDownEvent, ElementInputHandler, EntityInputHandler, UTF16Selection, Pixels, Point, canvas, div, point, prelude::*, px, rgb};
    use std::ops::Range;

    struct MemoryView {
        filter: &'static str,
        focus: FocusHandle,
        input: String,
        marked: Option<Range<usize>>,
        selection: Range<usize>,
        editing: Option<String>,
        pending_delete: Option<String>,
        error: String,
        entries: Vec<(String, Value)>,
        habits_summary: String,
    }

    impl MemoryView {
        fn byte(&self, offset: usize) -> usize {
            let mut count = 0;
            for (index, character) in self.input.char_indices() {
                if count >= offset { return index; }
                count += character.len_utf16();
            }
            self.input.len()
        }

        fn utf16(&self, range: Range<usize>) -> Range<usize> {
            self.input[..range.start].encode_utf16().count()..self.input[..range.end].encode_utf16().count()
        }

        fn submit(&mut self, cx: &mut Context<Self>) {
            if let Some(id) = self.editing.clone() {
                match change(&id, Some(&self.input)) {
                    Ok(()) => { self.entries = list().unwrap_or_default(); self.habits_summary = habits(); self.editing = None; self.input.clear(); self.selection = 0..0; self.marked = None; self.error.clear(); }
                    Err(error) => self.error = error.to_string(),
                }
            } else {
                self.entries = if self.input.trim().is_empty() { list().unwrap_or_default() } else { search(&self.input, 200) };
            }
            cx.notify();
        }
    }

    impl EntityInputHandler for MemoryView {
        fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
            let bytes = self.byte(range.start)..self.byte(range.end);
            *actual = Some(self.utf16(bytes.clone()));
            Some(self.input[bytes].to_owned())
        }
        fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
            Some(UTF16Selection { range: self.utf16(self.selection.clone()), reversed: false })
        }
        fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
            self.marked.clone().map(|r| self.utf16(r))
        }
        fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) { self.marked = None; }
        fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
            let bytes = range.map(|r| self.byte(r.start)..self.byte(r.end)).or(self.marked.clone()).unwrap_or(self.selection.clone());
            self.input.replace_range(bytes.clone(), text);
            let end = bytes.start + text.len();
            self.selection = end..end;
            self.marked = None;
            cx.notify();
        }
        fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
            let start = range.as_ref().map(|r| self.byte(r.start)).or(self.marked.as_ref().map(|r| r.start)).unwrap_or(self.selection.start);
            self.replace_text_in_range(range, text, window, cx);
            if !text.is_empty() { self.marked = Some(start..start + text.len()); }
        }
        fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> { Some(bounds) }
        fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { Some(self.input.encode_utf16().count()) }
    }

    impl Render for MemoryView {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let entity = cx.entity();
            let focus = self.focus.clone();
            let (background, foreground) = crate::notification::theme();
            let base = rgb(background);
            let text = rgb(foreground);
            let muted = base.blend(text.opacity(0.65));
            let mut filters = div().flex().gap_2();
            for (key, label) in [("", "全部"), ("done", "成果"), ("failed", "挫折"), ("note", "笔记"), ("feedback", "反馈")] {
                filters = filters.child(div().id(format!("filter-{key}")).px_3().py_2().rounded_md()
                    .bg(text.opacity(if self.filter == key { 0.15 } else { 0.04 }))
                    .cursor_pointer().child(label).on_click(cx.listener(move |view, _, _, cx| {
                        view.filter = key;
                        view.pending_delete = None;
                        cx.notify();
                    })));
            }
            let mut rows = div().id("memories").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
            for (id, entry) in self.entries.iter().rev().filter(|(_, entry)| self.filter.is_empty() || entry["kind"] == self.filter).take(200) {
                let record_id = id.clone();
                let edit_id = id.clone();
                let edit_text = entry["text"].as_str().unwrap_or("").to_owned();
                let confirming = self.pending_delete.as_ref() == Some(id);
                rows = rows.child(div().flex().gap_3().py_3().border_b_1().border_color(text.opacity(0.09))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                        .child(div().text_size(px(11.)).text_color(muted).child(format!("{}  {}", entry["time"].as_str().unwrap_or(""), entry["kind"].as_str().unwrap_or(""))))
                        .child(div().text_size(px(14.)).child(entry["text"].as_str().unwrap_or("").to_owned())))
                    .child(div().id(format!("edit-{id}")).cursor_pointer().text_size(px(12.)).child("编辑")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.editing = Some(edit_id.clone());
                            view.input = edit_text.clone();
                            view.selection = view.input.len()..view.input.len();
                            view.marked = None;
                            view.focus.focus(window, cx);
                            cx.notify();
                        })))
                    .child(div().id(format!("delete-{id}")).text_size(px(12.)).cursor_pointer().text_color(rgb(0xe8a46e))
                        .child(if confirming { "确认删除" } else { "删除" })
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if view.pending_delete.as_ref() == Some(&record_id) {
                                match change(&record_id, None) {
                                    Ok(()) => { view.entries = list().unwrap_or_default(); view.habits_summary = habits(); view.error.clear(); },
                                    Err(error) => view.error = error.to_string(),
                                }
                                view.pending_delete = None;
                            } else { view.pending_delete = Some(record_id.clone()); }
                            cx.notify();
                        }))));
            }
            div().size_full().bg(base).text_color(text).font_family("Noto Sans CJK SC").p_5().flex().flex_col().gap_3()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" if view.marked.is_none() => view.submit(cx),
                        "a" if event.keystroke.modifiers.control => { view.selection = 0..view.input.len(); cx.notify(); }
                        "v" if event.keystroke.modifiers.control => if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) { view.replace_text_in_range(None, &text, window, cx); },
                        "backspace" => {
                            if view.selection.is_empty() {
                                let cursor = view.selection.start;
                                view.selection = view.input[..cursor].char_indices().next_back().map_or(0, |(i,_)| i)..cursor;
                            }
                            view.replace_text_in_range(None, "", window, cx);
                        }
                        _ => {}
                    }
                }))
                .child(div().flex().justify_between().items_center()
                    .child(div().text_size(px(21.)).font_weight(FontWeight::BOLD).child("共同记忆"))
                    .child(div().id("refresh").cursor_pointer().text_color(muted).child("刷新").on_click(cx.listener(|view, _, _, cx| {
                        view.entries = list().unwrap_or_default(); view.habits_summary = habits(); view.pending_delete = None; cx.notify();
                    }))))
                .child(div().text_size(px(13.)).text_color(muted).child(self.habits_summary.clone()))
                .child(div().flex().items_center().gap_2()
                    .child(div().flex_1().min_h(px(36.)).p_2().border_1().border_color(text.opacity(0.2)).rounded_md()
                        .child(if self.input.is_empty() { "搜索记忆".to_owned() } else { self.input.clone() })
                        .child(canvas(|_,_,_| (),move |bounds,_,window,cx| { window.handle_input(&focus, ElementInputHandler::new(bounds,entity),cx); }).w_full().h(px(1.))))
                    .child(div().id("submit-memory").cursor_pointer().child(if self.editing.is_some() { "保存" } else { "搜索" }).on_click(cx.listener(|view,_,_,cx| view.submit(cx))))
                    .child(div().id("cancel-memory").cursor_pointer().child("清空").on_click(cx.listener(|view,_,_,cx| { view.input.clear(); view.editing=None; view.selection=0..0; view.marked=None; view.submit(cx); }))))
                .child(filters)
                .when(!self.error.is_empty(), |div| div.child(self.error.clone()))
                .child(rows)
        }
    }

    gpui_platform::application().run(|cx: &mut App| {
        let opening = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.), px(0.)), size: Size::new(px(700.), px(550.)) })),
            app_id: Some("anima-memory".into()),
            ..Default::default()
        }, |window, cx| { let focus = cx.focus_handle(); focus.focus(window,cx); cx.new(|_| MemoryView { filter: "", focus, input: String::new(), marked: None, selection: 0..0, editing: None, pending_delete: None, error: String::new(), entries: list().unwrap_or_default(), habits_summary: habits() }) });
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                eprintln!("Anima: {error}");
                let _ = cx.update(|cx| cx.quit());
            }
        }).detach();
    });
}

/// Explicitly configured embedding provider, with cached vectors per record.
pub fn semantic_search(query: &str, limit: usize) -> Result<Vec<(String, Value)>, String> {
    search_vectors(query, limit, false)
}

pub fn chat_search(query: &str, limit: usize) -> Result<Vec<(String, Value)>, String> {
    search_vectors(query, limit, true)
}

fn search_vectors(query: &str, limit: usize, interactive: bool) -> Result<Vec<(String, Value)>, String> {
    let config = crate::cognition::config_section("embedding").ok_or("config.json 缺少 embedding 配置")?;
    let url = config["url"].as_str().ok_or("config.json embedding 缺少 url")?.trim_end_matches('/');
    let url = if url.ends_with("/embeddings") { url.to_owned() } else { format!("{url}/embeddings") };
    let model = config["model"].as_str().ok_or("config.json embedding 缺少 model")?;
    let embed = |input: &str| -> Result<Vec<f64>, String> {
        use std::process::{Command, Stdio};
        let mut command = Command::new("curl");
        command.args(["--fail", "--silent", "--show-error", "--max-time", if interactive { "2" } else { "30" }, "-H", "Content-Type: application/json", "--data-binary", "@-"]);
        if let Some(key) = config["api_key"].as_str() {
            if key.contains(['\r','\n']) { return Err("无效 API Key".into()); }
            command.env("ANIMA_EMBEDDING_KEY", key).args(["--variable", "%ANIMA_EMBEDDING_KEY", "--expand-header", "Authorization: Bearer {{ANIMA_EMBEDDING_KEY}}"]);
        }
        let mut child = command.args(["--", &url]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        child.stdin.take().ok_or("无法写入请求")?.write_all(json!({"model":model,"input":input}).to_string().as_bytes()).map_err(|e| e.to_string())?;
        let result = child.wait_with_output().map_err(|e| e.to_string())?;
        if !result.status.success() { return Err("Embedding 请求失败".into()); }
        let value: Value = serde_json::from_slice(&result.stdout).map_err(|e| e.to_string())?;
        let vector: Vec<f64> = serde_json::from_value(value["data"][0]["embedding"].clone()).map_err(|e| e.to_string())?;
        if vector.is_empty() || vector.iter().any(|x| !x.is_finite()) { return Err("无效向量".into()); }
        Ok(vector)
    };
    let query_vector = embed(query)?;
    let query_norm = query_vector.iter().map(|a| a*a).sum::<f64>().sqrt();
    let entries = list().map_err(|e| e.to_string())?;
    let cache_path = crate::monitor::state_dir().map_err(|e| e.to_string())?.join("embeddings.json");
    let mut cache: Value = fs::read_to_string(&cache_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    if cache["model"] != model || cache["url"] != url { cache = json!({"model":model,"url":url,"vectors":{}}); }
    let mut ranked = Vec::new();
    for (id, entry) in entries.into_iter().rev().filter(|(_, entry)| matches!(entry["kind"].as_str(), Some("done" | "failed" | "note" | "agent-turn"))).take(200) {
        let vector = match serde_json::from_value::<Vec<f64>>(cache["vectors"][&id].clone()) {
            Ok(vector) if vector.len() == query_vector.len() => vector,
            _ if interactive => continue,
            _ => {
                let vector = embed(entry["text"].as_str().unwrap_or(""))?;
                cache["vectors"][&id] = json!(vector);
                vector
            }
        };
        if vector.len() != query_vector.len() { continue; }
        let dot = vector.iter().zip(&query_vector).map(|(a,b)| a*b).sum::<f64>();
        let norm = vector.iter().map(|a| a*a).sum::<f64>().sqrt() * query_norm;
        if norm > 0. { ranked.push((dot/norm,id,entry)); }
    }
    if !interactive {
        let temp = cache_path.with_extension(format!("{}.tmp",std::process::id()));
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp).map_err(|e| e.to_string())?;
        file.write_all(cache.to_string().as_bytes()).map_err(|e| e.to_string())?;
        fs::rename(temp, cache_path).map_err(|e| e.to_string())?;
    }
    ranked.sort_by(|a,b| b.0.total_cmp(&a.0));
    Ok(ranked.into_iter().take(limit).map(|(_,id,entry)| (id,entry)).collect())
}

pub fn codex_notify(payload: &str) -> io::Result<()> {
    let event: Value = serde_json::from_str(payload)?;
    if event["type"] == "agent-turn-complete" {
        append("agent-turn", "Codex · 一轮对话结束")?;
    }
    Ok(())
}
