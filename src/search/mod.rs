mod index;
pub fn warm_cache() { index::warm_cache(); }

use gpui::{App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Pixels, Point, Size, TextAlign, TextRun, UTF16Selection, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, canvas, div, fill, font, layer_shell::*, point, prelude::*, px, rgb};
use index::{Entry, Index};
use std::{io, ops::Range, os::unix::net::UnixDatagram, sync::{Arc, atomic::Ordering}, time::Duration};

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
}
impl Search {
    fn refresh(&mut self, cx: &mut Context<Self>) {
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
                if this.generation == generation { this.results = results; this.selection = cursor..cursor; cx.notify(); }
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
        if key == "tab" && !self.results.is_empty() {
            let path = self.results[self.selected].path.to_string_lossy().into_owned();
            let range = self.selection.clone();
            self.input.replace_range(range.clone(), &path);
            let cursor = range.start + path.len();
            self.selection = cursor..cursor;
            self.refresh(cx);
            return;
        }
        match key {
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
        let input = if self.input.is_empty() { "搜索应用、文件、文件夹、命令、脚本或日志…".to_owned() } else { self.input.clone() };
        let line = window.text_system().shape_line(input.into(), px(20.), &[TextRun { len: if self.input.is_empty() { "搜索应用、文件、文件夹、命令、脚本或日志…".len() } else { self.input.len() }, font: font(crate::ui_font(window)), color: if self.input.is_empty() { muted.into() } else { text.into() }, background_color: None, underline: None, strikethrough: None }], None);
        let focus = self.focus.clone();
        let entity = cx.entity();
        let selection = self.selection.clone();
        let mut results = div().id("results").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col().gap_1();
        for (i, entry) in self.results.iter().enumerate() {
            results = results.child(div().id(i).flex_none().px_3().py_2().rounded_md().bg(if i == self.selected { accent.opacity(0.24) } else { base.opacity(0.) })
                .cursor_pointer().on_click(cx.listener(move |this, _, _, cx| { this.selected = i; cx.notify(); }))
                .child(div().flex().items_center().gap_3().child(div().size(px(30.)).flex_none().flex().items_center().justify_center().child(
                    entry.icon.as_deref().and_then(|path| result_icon(path, window, cx))
                        .unwrap_or_else(|| div().text_size(px(23.)).child(type_icon(entry)).into_any_element())))
                    .child(div().flex_1().min_w_0().child(div().flex().justify_between().child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(entry.name.clone())).child(div().text_size(px(13.)).text_color(muted).child(entry.kind.label())))
                        .child(div().text_size(px(13.)).line_height(px(18.)).text_color(muted).overflow_hidden().whitespace_nowrap().child(format!("{}  ·  {}", entry.action, entry.detail))))));
        }
        let result_count = self.results.len();
        if result_count == 0 && !self.input.trim().is_empty() {
            results = results.child(div().flex_none().px_3().py_3().text_sm().text_color(muted).child("没有匹配结果"));
        }
        div().size_full().p_1().child(div().size_full().rounded_xl().border_1().border_color(accent.opacity(0.5)).bg(base).text_color(text).font_family(crate::ui_font(window)).p_4().flex().flex_col().gap_3()
            .track_focus(&self.focus).on_key_down(cx.listener(Self::key))
            .child(div().flex().justify_between().text_size(px(15.)).font_weight(FontWeight::MEDIUM).text_color(muted).child("Anima 搜索").child("Alt+F"))
            .child(div().id("query").p_3().rounded_lg().bg(text.opacity(0.04)).on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.focus.focus(window, cx)))
                .child(canvas(|_, _, _| (), move |bounds, _, window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    let origin = bounds.origin;
                    if !selection.is_empty() {
                        let start = line.x_for_index(selection.start);
                        let end = line.x_for_index(selection.end);
                        window.paint_quad(fill(Bounds::new(origin + point(start, px(0.)), Size::new(end-start, px(28.))), accent.opacity(0.3)));
                    }
                    let _ = line.paint(origin, px(28.), TextAlign::Left, None, window, cx);
                    let x = line.x_for_index(selection.end);
                    window.paint_quad(fill(Bounds::new(origin + point(x, px(3.)), Size::new(px(1.5), px(22.))), accent));
                }).w_full().h(px(28.))))
            .child(results)
            .when(!self.error.is_empty(), |el| el.child(div().text_sm().text_color(rgb(0xe8a46e)).child(self.error.clone())))
            .child(div().text_size(px(12.)).text_color(muted).child("↑ ↓ 选择    Enter 执行    Tab 补全路径    Esc 关闭"))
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
    let index = Index::start();
    gpui_platform::application().run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            let mut current: Option<gpui::WindowHandle<Search>> = None;
            let mut initial = true;
            loop {
                let mut buffer = [0; 16];
                let mut requested = initial;
                initial = false;
                while socket.recv(&mut buffer).is_ok() { requested = true; }
                if requested {
                    if let Some(old) = current.take() { let _ = old.update(cx, |_, window, _| window.remove_window()); }
                    let index = index.clone();
                    let opening = cx.update(|cx| cx.open_window(WindowOptions {
                        titlebar: None,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), Size::new(px(680.), px(190.))))),
                        app_id: Some("anima-search".into()),
                        window_background: WindowBackgroundAppearance::Transparent,
                        kind: WindowKind::LayerShell(LayerShellOptions { namespace: "anima-search".into(), layer: Layer::Overlay, keyboard_interactivity: KeyboardInteractivity::Exclusive, ..Default::default() }),
                        ..Default::default()
                    }, |window, cx| {
                        window.resize(Size::new(px(680.), px(190.)));
                        let focus = cx.focus_handle();
                        focus.focus(window, cx);
                        let entity = cx.new(|cx| {
                            let revision = index.revision.load(Ordering::Relaxed);
                            let mut search = Search { focus, input: String::new(), selection: 0..0, marked: None, index, results: Vec::new(), selected: 0, revision, generation: 0, error: String::new(), scroll: gpui::ScrollHandle::new() };
                            search.refresh(cx);
                            search
                        });
                        let handle = window.window_handle();
                        cx.subscribe(&entity, move |_, _: &Dismiss, cx| { let _ = handle.update(cx, |_, window, _| window.remove_window()); }).detach();
                        entity
                    }));
                    match opening.await { Ok(handle) => current = Some(handle), Err(error) => { eprintln!("Anima search: {error}"); let _ = cx.update(|cx| cx.quit()); break; } }
                }
                if let Some(window) = current {
                    let _ = window.update(cx, |this, _, cx| {
                        let revision = this.index.revision.load(Ordering::Relaxed);
                        if revision != this.revision { this.revision = revision; this.refresh(cx); }
                    });
                    let _ = window.update(cx, |this, window, _| {
                        // Reserve a complete result row even for the initial empty query, which
                        // still lists applications. This prevents the scroll viewport clipping
                        // the first row against the fixed footer.
                        let visible_rows = this.results.len().clamp(usize::from(!this.input.is_empty()), 8);
                        let height = (190.0 + visible_rows as f32 * 56.0).min(638.0);
                        if window.viewport_size().height != px(height) { window.resize(Size::new(px(680.), px(height))); }
                    });
                }
                cx.background_executor().timer(Duration::from_millis(50)).await;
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
