mod index;
pub fn warm_cache() { index::warm_cache(); }

use gpui::{App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Pixels, Point, Size, TextAlign, TextRun, UTF16Selection, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div, fill, font, layer_shell::*, point, prelude::*, px, rgb};
use index::{Entry, Index};
use std::{io, io::BufRead, ops::Range, os::unix::net::UnixDatagram, process::{Command, Stdio}, sync::{Arc, atomic::Ordering}, time::Duration};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab { Search, Chat, Notifications }

fn notification_history() -> Vec<Value> {
    let records: Vec<_> = crate::memory::list().unwrap_or_default().into_iter().map(|(_, value)| value).collect();
    let full_notifications: Vec<_> = records.iter().filter(|value| value["kind"] == "notification")
        .filter_map(|value| Some((value["title"].as_str()?.to_owned(), chrono::DateTime::parse_from_rfc3339(value["time"].as_str()?).ok()?))).collect();
    records.into_iter().filter(|value| {
        value["kind"] == "notification"
            || (value["kind"] == "notice" && !value["text"].as_str().is_some_and(|title| {
                let Some(time) = value["time"].as_str().and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok()) else { return false; };
                full_notifications.iter().any(|(full, full_time)| full == title && time.signed_duration_since(full_time.clone()).num_seconds().abs() <= 60)
            }))
            || value["kind"] == "done" || value["kind"] == "failed"
    }).collect()
}

pub fn watch_notifications() -> io::Result<()> {
    let dir = crate::monitor::state_dir()?;
    let lock = std::fs::File::options().create(true).truncate(false).write(true).open(dir.join("desktop-notification-watcher.lock"))?;
    if lock.try_lock().is_err() { return Ok(()); }
    let server = crate::bus::history_lock()?;
    loop {
        let child = Command::new("dbus-monitor")
            .args(["--session", "type='method_call',interface='org.freedesktop.Notifications',member='Notify'"])
            .stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else { std::thread::sleep(Duration::from_secs(5)); continue; };
        if let Some(stdout) = child.stdout.take() {
            let mut watching = false;
            let mut fields = Vec::new();
            for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.contains("member=Notify") && line.contains("org.freedesktop.Notifications") {
                    watching = true;
                    fields.clear();
                    continue;
                }
                if !watching { continue; }
                let Some(value) = line.trim().strip_prefix("string ") else { continue; };
                if let Some(value) = dbus_string(value) { fields.push(value); }
                if fields.len() == 4 {
                    let app = &fields[0];
                    let title = &fields[2];
                    let body = &fields[3];
                    if server.try_lock().is_ok() {
                        server.unlock()?;
                    } else {
                        watching = false;
                        continue;
                    }
                    if !title.is_empty() || !body.is_empty() {
                        if let Err(error) = crate::memory::append_notification(app, title, body) {
                            eprintln!("Anima desktop notification history: {error}");
                        }
                    }
                    watching = false;
                }
            }
        }
        let _ = child.wait();
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn dbus_string(value: &str) -> Option<String> {
    let inner = value.strip_prefix('"')?.strip_suffix('"')?;
    let mut result = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' { result.push(ch); continue; }
        match chars.next()? {
            'n' => result.push('\n'), 'r' => result.push('\r'), 't' => result.push('\t'),
            '\\' => result.push('\\'), '"' => result.push('"'), 'x' => {
                let hex: String = chars.by_ref().take(2).collect();
                result.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }, escaped => result.push(escaped),
        }
    }
    Some(result)
}

#[derive(Default)]
struct Chat {
    messages: Vec<(bool, String)>,
    pending: bool,
}

struct Search {
    focus: FocusHandle,
    input: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    index: Arc<Index>,
    results: Vec<Entry>,
    selected: usize,
    revision: usize,
    generation: usize,
    error: String,
    scroll: gpui::ScrollHandle,
    tab: Tab,
    chat: gpui::Entity<Chat>,
    chat_scroll: gpui::ScrollHandle,
    notifications: Vec<Value>,
    loading: bool,
    cursor_visible: bool,
}
impl Search {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.tab != Tab::Search { self.generation += 1; }
        if self.tab == Tab::Chat { self.loading = false; cx.notify(); return; }
        if self.tab == Tab::Notifications {
            self.loading = true;
            let query = self.input.trim().to_lowercase();
            self.notifications = notification_history().into_iter()
                .filter(|value| query.is_empty() || format!("{} {} {}", value["notification_kind"], value["title"], value["text"]).to_lowercase().contains(&query))
                .collect();
            self.loading = false;
            cx.notify();
            return;
        }
        self.loading = true;
        self.generation += 1;
        let generation = self.generation;
        let query = self.input.clone();
        let cursor = self.selection.end;
        let index = self.index.clone();
        self.selected = 0;
        self.scroll.scroll_to_top_of_item(0);
        self.error.clear();
        let delay = if query.is_empty() { Duration::ZERO } else { Duration::from_millis(80) };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            if !this.read_with(cx, |this, _| this.generation == generation).unwrap_or(false) { return; }
            let results = cx.background_executor().spawn(async move { index.search(&query) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.results = results;
                    this.selection = cursor..cursor;
                    this.loading = false;
                    cx.notify();
                }
            });
        }).detach();
        cx.notify();
    }
    fn launch(&mut self, cx: &mut Context<Self>) {
        if self.marked.is_some() { return; }
        if let Some(entry) = self.results.get(self.selected) {
            if entry.kind == index::Kind::Build { return; }
            if entry.kind == index::Kind::ShellFunction {
                let mut command = std::process::Command::new("xdg-open");
                command.arg(&entry.path);
                if let Err(error) = command.spawn() { self.error = error.to_string(); cx.notify(); }
                return;
            }
            match entry.launch() {
                Ok(()) => cx.emit(Dismiss),
                Err(error) => { self.error = format!("无法启动，请检查 gio、xdg-open 和 xdg-terminal-exec 是否可用。{error}"); cx.notify(); }
            }
        }
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" { cx.emit(Dismiss); return; }
        if self.marked.is_some() { return; }
        if key == "tab" && !self.results.is_empty() && self.tab == Tab::Search {
            let path = self.results[self.selected].path.to_string_lossy().into_owned();
            let range = self.selection.clone();
            self.input.replace_range(range.clone(), &path);
            let cursor = range.start + path.len();
            self.selection = cursor..cursor;
            self.refresh(cx);
            return;
        }
        match key {
            "enter" if self.tab == Tab::Chat => {
                let text = self.input.trim().to_owned();
                if text.is_empty() || self.chat.read(cx).pending { return; }
                self.input.clear();
                self.selection = 0..0;
                self.chat.update(cx, |chat, cx| {
                    chat.messages.push((true, text.clone()));
                    chat.pending = true;
                    cx.notify();
                    cx.spawn(async move |chat, cx| {
                        let answer = cx.background_executor().spawn(async move {
                            crate::cognition::chat(&text).unwrap_or_else(|error| format!("发送失败：{error}"))
                        }).await;
                        let _ = chat.update(cx, |chat, cx| {
                            chat.messages.push((false, answer));
                            chat.pending = false;
                            cx.notify();
                        });
                    }).detach();
                });
            }
            "enter" => self.launch(cx),
            "up" | "down" if !self.results.is_empty() => {
                self.selected = if key == "up" { self.selected.checked_sub(1).unwrap_or(self.results.len() - 1) } else { (self.selected + 1) % self.results.len() };
                self.scroll.scroll_to_item(self.selected);
                cx.notify();
            }
            "backspace" | "delete" => {
                let range = if !self.selection.is_empty() { self.selection.clone() }
                    else if key == "backspace" { self.input[..self.selection.start].char_indices().next_back().map_or(0, |(i, _)| i)..self.selection.start }
                    else { self.selection.end..self.input[self.selection.end..].chars().next().map_or(self.input.len(), |c| self.selection.end + c.len_utf8()) };
                self.input.replace_range(range.clone(), "");
                self.selection = range.start..range.start;
                self.refresh(cx);
            }
            "a" if event.keystroke.modifiers.control => { self.selection = 0..self.input.len(); cx.notify(); }
            "left" | "right" | "home" | "end" => {
                let cursor = match key {
                    "home" => 0, "end" => self.input.len(),
                    "left" => self.input[..self.selection.start].char_indices().next_back().map_or(0, |(i, _)| i),
                    _ => self.input[self.selection.end..].chars().next().map_or(self.input.len(), |c| self.selection.end+c.len_utf8()),
                };
                self.selection = cursor..cursor;
                cx.notify();
            }
            "v" if event.keystroke.modifiers.control => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) { self.replace_text_in_range(None, &text, window, cx); }
            }
            _ => {}
        }
    }
}
struct Dismiss;
struct SearchSvg;

impl gpui::Asset for SearchSvg {
    type Source = (std::path::PathBuf, i32);
    type Output = Option<std::sync::Arc<gpui::RenderImage>>;

    fn load((path, pixels): Self::Source, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            if std::fs::metadata(&path).ok()?.len() > 4 * 1024 * 1024 { return None; }
            let svg = renderer.parse_svg(&std::fs::read(path).ok()?).ok()?;
            let side = gpui::DevicePixels(pixels);
            renderer.render_parsed(&svg, gpui::SvgSize::Size(Size::new(side, side))).ok()
        }
    }
}

fn result_icon(path: &str, window: &mut Window, cx: &mut App) -> Option<gpui::AnyElement> {
    let path = std::path::PathBuf::from(path);
    let icon = if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("svg")) {
        let pixels = (30. * window.scale_factor()).round() as i32;
        gpui::img(window.use_asset::<SearchSvg>(&(path, pixels), cx)??)
    } else {
        gpui::img(path)
    };
    Some(icon.size(px(30.)).into_any_element())
}

impl gpui::EventEmitter<Dismiss> for Search {}
impl Render for Search {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (background, foreground) = crate::notification::theme();
        let base = rgb(background);
        let text = rgb(foreground);
        let accent = rgb(0x7fa38d);
        // Keep secondary text bright enough for Wayland fractional scaling. The
        // previous 65% blend looked washed out and became fuzzy in screenshots.
        let muted = base.blend(text.opacity(0.82));
        let placeholder = match self.tab { Tab::Search => "搜索应用、文件、文件夹、命令、脚本或日志…", Tab::Chat => "和 Anima 聊聊…", Tab::Notifications => "过滤历史通知…" };
        let input = if self.input.is_empty() { placeholder.to_owned() } else { self.input.clone() };
        let line = window.text_system().shape_line(input.clone().into(), px(20.), &[TextRun { len: input.len(), font: font(crate::ui_font(window)), color: if self.input.is_empty() { muted.into() } else { text.into() }, background_color: None, underline: None, strikethrough: None }], None);
        let focus = self.focus.clone();
        let entity = cx.entity();
        let selection = self.selection.clone();
        let cursor_visible = self.cursor_visible;
        let mut results = div().id("results").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col().gap_1();
        if self.loading || self.index.building.load(Ordering::Relaxed) {
            for (i, (name_width, detail_width)) in [(150., 236.), (112., 182.), (188., 268.), (138., 214.), (164., 246.)].into_iter().enumerate() {
                results = results.child(div().id(format!("skeleton-{i}")).flex_none().px_3().py_2().rounded_md().bg(text.opacity(0.035))
                    .child(div().flex().items_center().gap_3()
                        .child(div().size(px(30.)).flex_none().rounded_full().bg(text.opacity(0.11)))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap_2()
                            .child(div().h(px(10.)).w(px(name_width)).rounded_md().bg(text.opacity(0.13)))
                            .child(div().h(px(8.)).w(px(detail_width)).rounded_md().bg(text.opacity(0.08))))));
            }
        } else {
            for (i, entry) in self.results.iter().enumerate() {
                results = results.child(div().id(i).flex_none().px_3().py_2().rounded_md().bg(if i == self.selected { accent.opacity(0.24) } else { base.opacity(0.) })
                    .cursor_pointer().on_click(cx.listener(move |this, _, _, cx| { this.selected = i; cx.notify(); }))
                    .child(div().flex().items_center().gap_3().child(div().size(px(30.)).flex_none().flex().items_center().justify_center().child(
                        entry.icon.as_deref().and_then(|path| result_icon(path, window, cx))
                            .unwrap_or_else(|| div().text_size(px(23.)).child(type_icon(entry)).into_any_element())))
                        .child(div().flex_1().min_w_0().child(div().flex().justify_between().child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(entry.name.clone())).child(div().text_size(px(13.)).text_color(muted).child(entry.kind.label())))
                            .child(div().text_size(px(13.)).line_height(px(18.)).text_color(muted).overflow_hidden().whitespace_nowrap().child(format!("{}  ·  {}", entry.action, entry.detail))))));
            }
        }
        let result_count = self.results.len();
        if result_count == 0 && !self.input.trim().is_empty() {
            results = results.child(div().flex_none().px_3().py_3().text_sm().text_color(muted).child("没有匹配结果"));
        }
        let conversation = self.chat.read(cx);
        let mut chat = div().id("chat").track_scroll(&self.chat_scroll).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_2();
        for (user, message) in &conversation.messages { chat = chat.child(div().flex_none().p_2().rounded_md().bg(text.opacity(if *user { 0.08 } else { 0.03 })).child(message.clone())); }
        if conversation.pending {
            chat = chat.child(div().flex_none().p_2().rounded_md().bg(text.opacity(0.04)).flex().flex_col().gap_2()
                .child(div().h(px(12.)).w(px(180.)).rounded_md().bg(text.opacity(if self.cursor_visible { 0.14 } else { 0.07 })))
                .child(div().h(px(12.)).w(px(260.)).rounded_md().bg(text.opacity(if self.cursor_visible { 0.11 } else { 0.055 })))
                .child(div().h(px(12.)).w(px(120.)).rounded_md().bg(text.opacity(if self.cursor_visible { 0.08 } else { 0.04 }))));
        }
        let mut notices = div().id("notifications").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col().gap_2();
        if self.loading {
            for (i, (title_width, body_width)) in [(104., 286.), (132., 232.), (92., 304.)].into_iter().enumerate() {
                notices = notices.child(div().id(format!("notice-skeleton-{i}")).flex_none().p_3().rounded_md().bg(text.opacity(0.04)).flex().flex_col().gap_2()
                    .child(div().h(px(8.)).w(px(title_width)).rounded_md().bg(text.opacity(0.11)))
                    .child(div().h(px(11.)).w(px(body_width)).rounded_md().bg(text.opacity(0.13)))
                    .child(div().h(px(8.)).w(px(body_width + 48.)).rounded_md().bg(text.opacity(0.08))));
            }
        } else {
            for notice in self.notifications.iter() {
                let time = notice["time"].as_str().unwrap_or("").replace('T', " ").chars().take(16).collect::<String>();
                notices = notices.child(div().flex_none().p_2().rounded_md().bg(text.opacity(0.04))
                    .child(div().text_size(px(12.)).text_color(muted).child(time))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(notice["title"].as_str().or_else(|| notice["text"].as_str()).unwrap_or("通知").to_owned()))
                    .when(notice["title"].as_str().is_some(), |card| card.child(div().mt_1().text_size(px(14.)).line_height(px(20.)).child(notice["text"].as_str().unwrap_or("").to_owned()))));
            }
        }
        let tabs = div().flex().gap_1().child(div().id("tab-search").px_3().py_1().rounded_md().bg(if self.tab == Tab::Search { accent.opacity(0.25) } else { text.opacity(0.04) }).cursor_pointer().child("搜索").on_click(cx.listener(|this,_,_,cx| { this.tab = Tab::Search; this.input.clear(); this.selection=0..0; this.refresh(cx); })))
            .child(div().id("tab-chat").px_3().py_1().rounded_md().bg(if self.tab == Tab::Chat { accent.opacity(0.25) } else { text.opacity(0.04) }).cursor_pointer().child("聊聊").on_click(cx.listener(|this,_,_,cx| { this.generation += 1;
                this.error.clear();
                this.chat_scroll.scroll_to_bottom();
                this.tab = Tab::Chat; this.input.clear(); this.selection=0..0; cx.notify(); })))
            .child(div().id("tab-notifications").px_3().py_1().rounded_md().bg(if self.tab == Tab::Notifications { accent.opacity(0.25) } else { text.opacity(0.04) }).cursor_pointer().child("历史通知").on_click(cx.listener(|this,_,_,cx| { this.tab = Tab::Notifications; this.input.clear(); this.selection=0..0; this.loading = true; this.notifications = notification_history(); this.loading = false; this.scroll.scroll_to_bottom(); cx.notify(); })));
        let input_box = div().id("query").p_3().rounded_lg().bg(text.opacity(0.04)).on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
            .child(canvas(|_, _, _| (), move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                let origin = bounds.origin;
                if !selection.is_empty() {
                    let start = line.x_for_index(selection.start);
                    let end = line.x_for_index(selection.end);
                    window.paint_quad(fill(Bounds::new(origin + point(start, px(0.)), Size::new(end-start, px(28.))), accent.opacity(0.3)));
                }
                let _ = line.paint(origin, px(28.), TextAlign::Left, None, window, cx);
                if cursor_visible {
                    let x = line.x_for_index(selection.end);
                    window.paint_quad(fill(Bounds::new(origin + point(x, px(3.)), Size::new(px(1.5), px(22.))), accent));
                }
            }).w_full().h(px(28.)));
        let body = if self.tab == Tab::Chat {
            div().flex_1().min_h_0().flex().flex_col()
                .child(chat)
                .child(input_box)
                .into_any_element()
        } else if self.tab == Tab::Search {
            div().flex_1().min_h_0().flex().flex_col()
                .child(results)
                .child(input_box)
                .into_any_element()
        } else {
            div().flex_1().min_h_0().flex().flex_col()
                .child(notices)
                .child(input_box)
                .into_any_element()
        };
        div().size_full().p_1().child(div().size_full().rounded_xl().border_1().border_color(accent.opacity(0.5)).bg(base).text_color(text).font_family(crate::ui_font(window)).p_4().flex().flex_col().gap_3()
            .track_focus(&self.focus).on_key_down(cx.listener(Self::key))
            .child(div().flex().justify_between().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(muted).child("Anima 搜索").child("Alt+F"))
            .child(tabs)
            .child(body)
            .when(!self.error.is_empty(), |el| el.child(div().text_sm().text_color(rgb(0xe8a46e)).child(self.error.clone())))
            .child(div().text_size(px(12.)).text_color(muted).child(match self.tab {
                Tab::Chat if conversation.pending => "Anima 正在回复…    Esc 关闭",
                Tab::Chat => "Enter 发送    Esc 关闭",
                _ => "↑ ↓ 选择    Enter 执行    Tab 补全路径    Esc 关闭",
            }))
            )
    }
}

fn type_icon(entry: &Entry) -> &'static str {
    use index::Kind;
    match entry.kind {
        Kind::Application => "◈", Kind::Command | Kind::Script | Kind::ShellFunction => "⌘", Kind::Build | Kind::Log => "▤", Kind::Directory => "▰",
        Kind::File => match entry.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "png"|"jpg"|"jpeg"|"gif"|"webp"|"svg"|"bmp"|"avif" => "🖼", "pdf" => "📕", "md"|"markdown"|"mdx" => "Ⓜ",
            "txt"|"log"|"conf"|"ini"|"toml"|"yaml"|"yml"|"json"|"xml"|"csv" => "📄", "doc"|"docx"|"odt"|"rtf" => "📝",
            "xls"|"xlsx"|"ods" => "📊", "ppt"|"pptx"|"odp" => "📽", "zip"|"tar"|"gz"|"xz"|"7z"|"rar" => "🗜",
            "mp3"|"wav"|"flac"|"ogg"|"m4a" => "🎵", "mp4"|"mkv"|"webm"|"mov" => "🎬",
            "rs"|"py"|"js"|"ts"|"tsx"|"jsx"|"c"|"h"|"cpp"|"go"|"java"|"nix"|"sh" => "⌘", _ => "📄"
        }
    }
}

// A private per-user socket keeps a single search process and its in-memory index.
// Reopening recreates the layer surface so the compositor selects the current output.
pub fn open() -> io::Result<()> {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("watch-notifications").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
    let dir = crate::monitor::state_dir()?;
    let path = dir.join("search.sock");
    if path.exists() {
        let client = UnixDatagram::unbound()?;
        if client.send_to(b"open", &path).is_ok() { return Ok(()); }
        std::fs::remove_file(&path)?;
    }
    let socket = match UnixDatagram::bind(&path) {
        Ok(socket) => socket,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => { UnixDatagram::unbound()?.send_to(b"open", &path)?; return Ok(()); }
        Err(error) => return Err(error),
    };
    socket.set_nonblocking(true)?;
    let index = Index::new();
    gpui_platform::application().run(move |cx: &mut App| {
        // Keep in-flight replies alive when Alt+F replaces the window.
        let chat = cx.new(|_| Chat::default());
        cx.spawn(async move |cx| {
            let mut current: Option<gpui::WindowHandle<Search>> = None;
            let mut initial = true;
            let mut last_notification_refresh = std::time::Instant::now();
            loop {
                let mut buffer = [0; 16];
                let mut requested = initial;
                let first_open = initial;
                initial = false;
                while socket.recv(&mut buffer).is_ok() { requested = true; }
                if requested {
                    if let Some(old) = current.take() { let _ = old.update(cx, |_, window, _| window.remove_window()); }
                    let index = index.clone();
                    let chat = chat.clone();
                    let opening = cx.update(|cx| cx.open_window(WindowOptions {
                        titlebar: None,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), Size::new(px(680.), px(520.))))),
                        app_id: Some("anima-search".into()),
                        window_background: WindowBackgroundAppearance::Transparent,
                        kind: WindowKind::LayerShell(LayerShellOptions { namespace: "anima-search".into(), layer: Layer::Overlay, keyboard_interactivity: KeyboardInteractivity::Exclusive, ..Default::default() }),
                        ..Default::default()
                    }, move |window, cx| {
                        window.resize(Size::new(px(680.), px(520.)));
                        let focus = cx.focus_handle();
                        focus.focus(window, cx);
                        let entity = cx.new(|cx| {
                            let revision = index.revision.load(Ordering::Relaxed);
                            let notifications = notification_history();
                            let mut search = Search { focus, input: String::new(), selection: 0..0, marked: None, index, results: Vec::new(), selected: 0, revision, generation: 0, error: String::new(), scroll: gpui::ScrollHandle::new(), tab: Tab::Search, chat: chat.clone(), chat_scroll: gpui::ScrollHandle::new(), notifications, loading: true, cursor_visible: true };
                            if !chat.read(cx).pending {
                                chat.update(cx, |chat, _| {
                                    chat.messages = crate::cognition::history().into_iter()
                                        .filter_map(|entry| Some((entry["role"] == "user", entry["content"].as_str()?.to_owned())))
                                        .collect();
                                });
                            }
                            cx.observe(&chat, |this: &mut Search, _, cx| {
                                this.chat_scroll.scroll_to_bottom();
                                cx.notify();
                            }).detach();
                            search.results = search.index.search("");
                            search
                        });
                        let handle = window.window_handle();
                        cx.subscribe(&entity, move |_, _: &Dismiss, cx| { let _ = handle.update(cx, |_, window, _| window.remove_window()); }).detach();
                        entity
                    }));
                    match opening.await { Ok(handle) => current = Some(handle), Err(error) => { eprintln!("Anima search: {error}"); let _ = cx.update(|cx| cx.quit()); break; } }
                }
                if first_open { index.start(); }
                if let Some(window) = current {
                    let refresh_notifications = last_notification_refresh.elapsed() >= Duration::from_secs(1);
                    if refresh_notifications { last_notification_refresh = std::time::Instant::now(); }
                    let _ = window.update(cx, |this, _, cx| {
                        if refresh_notifications && this.tab == Tab::Notifications { this.refresh(cx); }
                        let revision = this.index.revision.load(Ordering::Relaxed);
                        if revision != this.revision { this.revision = revision; this.refresh(cx); }
                    });
                    let _ = window.update(cx, |this, _, cx| {
                        this.cursor_visible = !this.cursor_visible;
                        cx.notify();
                    });
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
        }).detach();
    });
    let _ = std::fs::remove_file(path);
    Ok(())
}

impl Search {
    fn byte(&self, utf16: usize) -> usize {
        let mut count = 0;
        for (index, ch) in self.input.char_indices() {
            if count >= utf16 { return index; }
            count += ch.len_utf16();
        }
        self.input.len()
    }
    fn utf16(&self, range: Range<usize>) -> Range<usize> {
        self.input[..range.start].encode_utf16().count()..self.input[..range.end].encode_utf16().count()
    }
}
impl EntityInputHandler for Search {
    fn text_for_range(&mut self, range: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let bytes = self.byte(range.start)..self.byte(range.end);
        *actual = Some(self.utf16(bytes.clone()));
        Some(self.input[bytes].to_owned())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf16(self.selection.clone()), reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|range| self.utf16(range))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) { self.marked = None; }
    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let bytes = range.map(|r| self.byte(r.start)..self.byte(r.end)).or(self.marked.clone()).unwrap_or(self.selection.clone());
        self.input.replace_range(bytes.clone(), text);
        let end = bytes.start + text.len();
        self.selection = end..end;
        self.marked = None;
        self.refresh(cx);
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let start = range.as_ref().map(|r| self.byte(r.start)).or(self.marked.as_ref().map(|r| r.start)).unwrap_or(self.selection.start);
        self.replace_text_in_range(range,text,window,cx);
        if !text.is_empty() { self.marked = Some(start..start+text.len()); }
    }
    fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> { Some(bounds) }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { Some(self.input.encode_utf16().count()) }
}
