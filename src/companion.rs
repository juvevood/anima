use gpui::{App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, Size, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, rgb};
use serde_json::{Value, json};

pub fn mood() -> (&'static str, u32) {
    let entries = crate::monitor::memories();
    let recent = entries.iter().rev().find(|entry| entry["kind"] == "emotion");
    let name = recent.and_then(|entry| {
        let time = chrono::DateTime::parse_from_rfc3339(entry["time"].as_str()?).ok()?;
        (chrono::Local::now().signed_duration_since(time).num_minutes() < 30).then(|| entry["text"].as_str()).flatten()
    }).unwrap_or("calm");
    match name {
        "joy" => ("开心", 0xeab875),
        "care" => ("关怀", 0xe8a46e),
        "alert" | "urgent" => ("担忧", 0xd96b52),
        "night" => ("晚安", 0xa69acb),
        _ => ("平静", 0x7fa38d),
    }
}

use gpui::{CursorStyle, ElementInputHandler, EntityInputHandler, MouseButton, Pixels, Point, TextAlign, TextRun, UTF16Selection, canvas, fill, font};
use std::ops::Range;

struct Chat {
    compact: bool,
    resident: bool,
    collapsed: bool,
    topic_key: Option<String>,
    focus: FocusHandle,
    input: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    messages: Vec<Value>,
    busy: bool,
    error: String,
}

impl Chat {
    fn send_prompt(&mut self, prompt: &str, cx: &mut Context<Self>) {
        if self.busy || self.marked.is_some() { return; }
        self.input.clear();
        self.selection = 0..0;
        self.messages.push(json!({"role":"user","content":prompt}));
        self.busy = true;
        self.error.clear();
        let message = prompt.to_owned();
        let topic_key = self.topic_key.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = cx.background_executor().spawn(async move {
                crate::cognition::chat_with_topic(&message, topic_key.as_deref())
            }).await;
            let _ = this.update(cx, |chat, cx| {
                chat.busy = false;
                match answer {
                    Ok(answer) => {
                        chat.topic_key = None;
                        chat.messages.push(json!({"role":"assistant","content":answer}));
                    }
                    Err(error) => chat.error = error,
                }
                cx.notify();
            });
        }).detach();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.marked.is_some() || self.input.trim().is_empty() { return; }
        let message = std::mem::take(&mut self.input);
        self.send_prompt(&message, cx);
    }


}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input_entity = cx.entity();
        let input_focus = self.focus.clone();
        let (background, foreground) = crate::notification::theme();
        let base = rgb(background);
        let text = rgb(foreground);
        let (emotion, hue) = mood();
        let accent = rgb(hue);
        if self.collapsed {
            return div().id("presence").size_full().rounded(px(10.)).bg(base)
                .flex().items_center().justify_center().cursor_pointer()
                .hover(|style| style.bg(base.blend(accent.opacity(0.15))))
                .child(crate::notification::pulse(accent))
                .on_click(cx.listener(|chat, _, window, cx| {
                    chat.collapsed = false;
                    chat.messages = crate::cognition::history();
                    window.resize(Size::new(px(352.), px(390.)));
                    chat.focus.focus(window, cx);
                    cx.notify();
                })).into_any_element();
        }
        let muted = base.blend(text.opacity(0.65));
        let now = chrono::Local::now();
        let context = if self.compact { Value::Null } else { crate::cognition::recent_context() };
        let focus_minutes = context["focus_minutes"].as_u64().unwrap_or(0);
        let event_count = context["recent_events"].as_array().map_or(0, Vec::len);
        let phase = match context["phase"].as_str().unwrap_or("quiet") {
            "focused" => "专注中",
            "working" => "工作中",
            "recovering" => "整理中",
            "returned" => "刚回来",
            "completed" => "刚完成",
            _ => "安静陪伴",
        };
        let status = if self.busy { "正在想" } else if event_count > 0 { "刚刚陪你留意着" } else { "随时在这里" };
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let placeholder = self.input.is_empty() && !focused;
        let display = if placeholder { "想和我说些什么？".to_owned() } else { self.input.clone() };
        let line_height = px(24.);
        let input_width = (window.viewport_size().width - px(66.)).max(px(1.));
        let run = TextRun {
            len: display.len(),
            font: font("Noto Sans CJK SC"),
            color: if placeholder { muted.into() } else { text.into() },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines = window.text_system().shape_text(display.into(), px(15.), &[run], Some(input_width), None).unwrap_or_default();
        let input_height = lines.iter().map(|line| line.size(line_height).height).sum::<Pixels>().max(line_height);
        let selection = self.selection.clone();
        let mut messages = div().id("conversation").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_4();
        for message in self.messages.iter().skip(if self.compact { self.messages.len().saturating_sub(2) } else { 0 }) {
            let user = message["role"] == "user";
            messages = messages.child(div().w_full().flex().flex_col().gap_1()
                .child(div().text_size(px(11.)).text_color(if user { muted } else { accent }).child(if user { "你" } else { "Anima" }))
                .child(div().p_3().rounded_lg().bg(text.opacity(if user { 0.08 } else { 0.03 })).text_size(px(15.)).line_height(px(24.))
                    .child(message["content"].as_str().unwrap_or("").to_owned())));
        }
        div().size_full().bg(base).text_color(text).font_family("Noto Sans CJK SC").p_5().flex().flex_col().gap_4()
            .when(self.compact, |element| element.rounded(px(10.)).border_1().border_color(accent.opacity(0.5)).p_3().gap_2())
            .on_key_down(cx.listener(|chat, event: &KeyDownEvent, window, cx| {
                if chat.busy || !chat.focus.is_focused(window) { return; }
                match event.keystroke.key.as_str() {
                    "enter" if chat.marked.is_none() => chat.send(cx),
                    "backspace" => {
                        let range = if chat.selection.is_empty() {
                            let end = chat.selection.start;
                            let start = chat.input[..end].char_indices().next_back().map_or(0, |(i,_)| i);
                            start..end
                        } else { chat.selection.clone() };
                        chat.input.replace_range(range.clone(), "");
                        chat.selection = range.start..range.start;
                        cx.notify();
                    }
                    "a" if event.keystroke.modifiers.control => { chat.selection = 0..chat.input.len(); cx.notify(); }
                    "left" | "right" | "home" | "end" => {
                        let cursor = match event.keystroke.key.as_str() {
                            "home" => 0, "end" => chat.input.len(),
                            "left" => chat.input[..chat.selection.start].char_indices().next_back().map_or(0, |(i,_)| i),
                            _ => chat.input[chat.selection.end..].chars().next().map_or(chat.input.len(), |c| chat.selection.end+c.len_utf8()),
                        };
                        chat.selection=cursor..cursor; cx.notify();
                    }
                    "v" if event.keystroke.modifiers.control => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) { chat.replace_text_in_range(None, &text, window, cx); }
                    }
                    _ => {},
                }
            }))
            .child(div().flex().items_center().gap_3()
                .child(crate::notification::pulse(accent))
                .child(div().flex_1().flex().flex_col().gap_1()
                    .child(div().font_weight(FontWeight::BOLD).text_size(px(16.)).text_color(accent).child("Anima"))
                    .when(!self.compact, |header| header.child(div().text_size(px(12.)).text_color(accent).child(format!("{emotion} · {phase} · {status}")))))
                .child(div().text_size(px(12.)).text_color(muted).child(now.format("%H:%M").to_string()))
                .when(self.compact, |header| header.child(div().id("collapse").cursor_pointer().px_2().child("收起")
                    .on_click(cx.listener(|chat, _, window, cx| {
                        if chat.resident {
                            chat.collapsed = true;
                            window.resize(Size::new(px(46.), px(40.)));
                            cx.notify();
                        } else { cx.quit(); }
                    })))))
            .when(!self.compact, |root| root.child(div().flex().gap_2()
                .child(div().flex_1().rounded_md().bg(text.opacity(0.05)).p_2()
                    .child(div().text_size(px(11.)).text_color(muted).child("最近两小时"))
                    .child(div().text_size(px(14.)).child(if event_count == 0 { "还没有新的动静".to_owned() } else { format!("记录了 {event_count} 个变化") })))
                .child(div().flex_1().rounded_md().bg(text.opacity(0.05)).p_2()
                    .child(div().text_size(px(11.)).text_color(muted).child("专注时间"))
                    .child(div().text_size(px(14.)).child(if focus_minutes == 0 { "准备好就开始".to_owned() } else { format!("已专注 {focus_minutes} 分钟") })))))
            .when(self.messages.is_empty() && !self.compact, |element| element.child(
                div().rounded_lg().border_1().border_color(accent.opacity(0.25)).bg(accent.opacity(0.06)).p_4()
                    .child(div().text_size(px(16.)).child("我在。"))
                    .child(div().mt_1().text_size(px(13.)).text_color(muted).line_height(px(21.)).child("可以告诉我现在在做什么，或者让我帮你整理一下今天的节奏。"))
                    .child(div().mt_3().flex().gap_2()
                        .child(div().id("review-today").cursor_pointer().rounded_md().bg(accent.opacity(0.16)).px_3().py_2().text_size(px(12.)).child("回顾今天")
                            .on_click(cx.listener(|chat, _, _, cx| chat.send_prompt("回顾一下今天的工作和进展", cx))))
                        .child(div().id("plan-rest").cursor_pointer().rounded_md().bg(text.opacity(0.06)).px_3().py_2().text_size(px(12.)).child("帮我安排休息")
                            .on_click(cx.listener(|chat, _, _, cx| chat.send_prompt("帮我安排一个合适的休息", cx)))))
            ))
            .child(messages)
            .when(!self.error.is_empty(), |element| element.child(div().text_color(rgb(0xe8a46e)).text_sm().child(self.error.clone())))
            .child(div().id("chat-input").rounded_lg().p_3().border_1()
                .border_color(accent.opacity(if focused { 0.75 } else { 0.3 }))
                .min_h(px(70.)).track_focus(&self.focus).tab_index(0).cursor(CursorStyle::IBeam)
                .on_mouse_down(MouseButton::Left, cx.listener(|chat, _, window, cx| {
                    chat.focus.focus(window, cx);
                    cx.notify();
                }))
                .child(canvas(|_, _, _| (), move |bounds, _, window, cx| {
                    window.handle_input(&input_focus, ElementInputHandler::new(bounds, input_entity), cx);
                    let mut origin = bounds.origin;
                    let mut offset = 0;
                    for line in &lines {
                        if let Err(error) = line.paint(origin, line_height, TextAlign::Left, None, window, cx) {
                            eprintln!("Anima: input rendering failed: {error}");
                        }
                        if focused && selection.is_empty() && selection.start >= offset && selection.start <= offset + line.len() {
                            if let Some(position) = line.position_for_index(selection.start - offset, line_height) {
                                window.paint_quad(fill(Bounds::new(origin + position + point(px(0.), px(3.)), Size::new(px(1.5), px(18.))), accent));
                            }
                        }
                        offset += line.len() + 1;
                        origin.y += line.size(line_height).height;
                    }
                }).w_full().h(input_height)))
            .child(div().flex().justify_between().items_center()
                .child(div().text_sm().text_color(muted).child(emotion))
                .child(div().id("send").cursor_pointer().px_4().py_2().rounded_md().bg(accent.opacity(0.22))
                    .child(if self.busy { "处理中…" } else { "发送" }).on_click(cx.listener(|chat, _, _, cx| chat.send(cx)))))
            .into_any_element()
    }
}

pub fn launch(topic: Option<String>) {
    if let Ok(exe) = std::env::current_exe() {
        if let Err(error) = std::process::Command::new(exe).arg("reply").args(topic).env_remove("ANIMA_TOPIC").spawn() {
            eprintln!("Anima reply: {error}");
        }
    }
}

pub fn open(topic_key: Option<String>, compact: bool, resident: bool) {
    use gpui::{WindowBackgroundAppearance, WindowKind, layer_shell::*};
    gpui_platform::application().run(move |cx: &mut App| {
        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.),px(0.)), size: Size::new(px(560.),px(600.)) })),
            app_id: Some("anima-companion".into()),
            ..Default::default()
        };
        if compact {
            let size = if resident { Size::new(px(46.), px(40.)) } else { Size::new(px(352.), px(390.)) };
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size)));
            options.titlebar = None;
            options.window_background = WindowBackgroundAppearance::Transparent;
            options.kind = WindowKind::LayerShell(LayerShellOptions {
                namespace: "anima-companion".into(), layer: Layer::Top,
                anchor: Anchor::BOTTOM | Anchor::RIGHT,
                margin: Some((px(0.), px(18.), px(if resident { 22. } else { 70. }), px(0.))),
                keyboard_interactivity: KeyboardInteractivity::OnDemand,
                ..Default::default()
            });
        }
        if let Err(error) = cx.open_window(options, move |window, cx| {
            let focus = cx.focus_handle();
            if !resident { focus.focus(window, cx); }
            cx.new(|cx| {
                cx.on_focus(&focus, window, |_, _, cx| cx.notify()).detach();
                cx.on_blur(&focus, window, |_, _, cx| cx.notify()).detach();
                cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
                let mut messages = crate::cognition::history();
                if let Some(topic) = topic_key.as_deref().and_then(|key| crate::initiative::current(Some(key))) {
                    messages.push(json!({"role":"assistant","content":topic.detail}));
                }
                if resident {
                    cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor().timer(std::time::Duration::from_secs(30)).await;
                            if this.update(cx, |_, cx| cx.notify()).is_err() { break; }
                        }
                    }).detach();
                }
                Chat { compact, resident, collapsed: resident, topic_key, focus, input: String::new(), selection: 0..0, marked: None, messages, busy: false, error: String::new() }
            })
        }) {
            eprintln!("Anima: {error}");
            cx.quit();
        }
    });
}

impl Chat {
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
impl EntityInputHandler for Chat {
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
        if self.busy { return; }
        let bytes = range.map(|r| self.byte(r.start)..self.byte(r.end)).or(self.marked.clone()).unwrap_or(self.selection.clone());
        self.input.replace_range(bytes.clone(), text);
        let end = bytes.start + text.len();
        self.selection = end..end;
        self.marked = None;
        cx.notify();
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let start = range.as_ref().map(|r| self.byte(r.start)).or(self.marked.as_ref().map(|r| r.start)).unwrap_or(self.selection.start);
        self.replace_text_in_range(range,text,window,cx);
        if !text.is_empty() && !self.busy { self.marked = Some(start..start+text.len()); }
    }
    fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> { Some(bounds) }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { Some(self.input.encode_utf16().count()) }
}
