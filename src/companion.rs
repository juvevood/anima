use gpui::{App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent, Size, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, rgb};
use serde_json::{Value, json};

pub fn mood() -> (&'static str, u32) {
    let entries = crate::monitor::memories();
    let recent = entries.iter().rev().find(|entry| entry["kind"] == "emotion");
    let name = recent.and_then(|entry| {
        let time = chrono::DateTime::parse_from_rfc3339(entry["time"].as_str()?).ok()?;
        (chrono::Local::now().signed_duration_since(time).num_minutes() < 30).then(|| entry["text"].as_str()).flatten()
    }).unwrap_or("calm");
    let english = !crate::language::current().is_chinese();
    match (name, english) {
        ("joy", false) => ("开心", 0xeab875),
        ("care", false) => ("关怀", 0xe8a46e),
        ("alert" | "urgent", false) => ("担忧", 0xd96b52),
        ("night", false) => ("晚安", 0xa69acb),
        ("joy", true) => ("Joy", 0xeab875),
        ("care", true) => ("Care", 0xe8a46e),
        ("alert" | "urgent", true) => ("Concern", 0xd96b52),
        ("night", true) => ("Good night", 0xa69acb),
        (_, true) => ("Calm", 0x7fa38d),
        _ => ("平静", 0x7fa38d),
    }
}

use gpui::{CursorStyle, ElementInputHandler, EntityInputHandler, MouseButton, Pixels, Point, TextAlign, TextRun, UTF16Selection, canvas, fill, font};
use std::{ops::Range, time::Duration};

fn reply_size() -> Size<Pixels> {
    Size::new(px(crate::notification::WIDTH + 24.), px(224.))
}

fn oversized_reply(window: &Window) -> bool {
    let viewport = window.viewport_size();
    viewport.width > reply_size().width || viewport.height > reply_size().height
}

struct Chat {
    mood: (&'static str, u32),
    compact: bool,
    topic_key: Option<String>,
    focus: FocusHandle,
    input: String,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    messages: Vec<Value>,
    conversation: gpui::ScrollHandle,
    blink: Option<gpui::Task<()>>,
    caret_visible: bool,
    busy: bool,
    error: String,
}

impl Chat {
    fn reset_caret(&mut self) {
        self.blink = None;
        self.caret_visible = true;
    }

    fn show_caret(&mut self, focused: bool, cx: &mut Context<Self>) -> bool {
        if !focused || !self.selection.is_empty() {
            self.reset_caret();
            return false;
        }
        if self.blink.is_none() {
            self.blink = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(530)).await;
                    if this.update(cx, |chat, cx| {
                        chat.caret_visible = !chat.caret_visible;
                        cx.notify();
                    }).is_err() { break; }
                }
            }));
        }
        self.caret_visible
    }

    fn send_prompt(&mut self, prompt: &str, cx: &mut Context<Self>) {
        if self.busy || self.marked.is_some() { return; }
        self.input.clear();
        self.selection = 0..0;
        self.messages.push(json!({"role":"user","content":prompt}));
        self.conversation.scroll_to_bottom();
        self.reset_caret();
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
                        chat.conversation.scroll_to_bottom();
                    }
                    Err(error) => {
                        if chat.input.is_empty() && chat.marked.is_none() {
                            chat.input = chat.messages.last().and_then(|m| m["content"].as_str()).unwrap_or_default().to_owned();
                            chat.selection = chat.input.len()..chat.input.len();
                            chat.messages.pop();
                        }
                        chat.error = error;
                    }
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
        if self.compact && oversized_reply(window) {
            return div().into_any_element();
        }
        let input_entity = cx.entity();
        let input_focus = self.focus.clone();
        let (background, foreground) = crate::notification::theme();
        let base = rgb(background);
        let text = rgb(foreground);
        let (emotion, hue) = self.mood;
        let language = crate::language::current();
        let t = move |zh: &'static str, en: &'static str| crate::language::text(language, zh, en);
        let accent = rgb(hue);
        let muted = base.blend(text.opacity(0.65));
        let now = chrono::Local::now();
        let context = if self.compact { Value::Null } else { crate::cognition::recent_context() };
        let focus_minutes = context["focus_minutes"].as_u64().unwrap_or(0);
        let event_count = context["recent_events"].as_array().map_or(0, Vec::len);
        let phase = match context["phase"].as_str().unwrap_or("quiet") {
            "focused" => t("专注中", "Focused"),
            "working" => t("工作中", "Working"),
            "recovering" => t("整理中", "Tidying up"),
            "returned" => t("刚回来", "Back"),
            "completed" => t("刚完成", "Completed"),
            _ => t("安静陪伴", "Quiet company"),
        };
        let status = if self.busy { t("正在想", "Thinking") } else if event_count > 0 { t("刚刚陪你留意着", "Keeping an eye on things") } else { t("随时在这里", "Here whenever you need") };
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let placeholder = self.input.is_empty() && !focused;
        let display = if placeholder { t("想和我说些什么？", "What would you like to talk about?").to_owned() } else { self.input.clone() };
        let line_height = px(24.);
        let input_width = (window.viewport_size().width - px(66.)).max(px(1.));
        let run = TextRun {
            len: display.len(),
            font: font(crate::ui_font(window)),
            color: if placeholder { muted.into() } else { text.into() },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines = window.text_system().shape_text(display.into(), px(15.), &[run], Some(input_width), None).unwrap_or_default();
        let input_height = lines.iter().map(|line| line.size(line_height).height).sum::<Pixels>().max(line_height);
        let selection = self.selection.clone();
        let show_caret = self.show_caret(focused, cx);
        let mut messages = div().id("conversation").flex_1().min_h_0().overflow_y_scroll()
            .track_scroll(&self.conversation).flex().flex_col().gap_4();
        for message in self.messages.iter().skip(if self.compact { self.messages.len().saturating_sub(1) } else { 0 }) {
            let user = message["role"] == "user";
            if self.compact {
                messages = messages.child(div().flex_none().w_full().text_size(px(14.)).line_height(px(21.))
                    .child(message["content"].as_str().unwrap_or("").to_owned()));
                continue;
            }
            messages = messages.child(div().flex_none().w_full().flex().flex_col().gap_1()
                .child(div().text_size(px(11.)).text_color(if user { muted } else { accent }).child(if user { "你" } else { "Anima" }))
                .child(div().p_3().rounded_lg().bg(text.opacity(if user { 0.08 } else { 0.03 })).text_size(px(15.)).line_height(px(24.))
                    .child(message["content"].as_str().unwrap_or("").to_owned())));
        }
        div().size_full().bg(base).text_color(text).font_family(crate::ui_font(window)).p_5().flex().flex_col().gap_4()
            .when(self.compact, |element| element.rounded(px(10.)).border_1().border_color(accent.opacity(0.5)).p_3().gap_2())
            .on_key_down(cx.listener(|chat, event: &KeyDownEvent, window, cx| {
                if chat.marked.is_some() || !chat.focus.is_focused(window) { return; }
                match event.keystroke.key.as_str() {
                    "enter" => chat.send(cx),
                    "backspace" => {
                        let range = if chat.selection.is_empty() {
                            let end = chat.selection.start;
                            let start = chat.input[..end].char_indices().next_back().map_or(0, |(i,_)| i);
                            start..end
                        } else { chat.selection.clone() };
                        chat.input.replace_range(range.clone(), "");
                        chat.selection = range.start..range.start;
                        chat.reset_caret();
                        cx.notify();
                    }
                    "a" if event.keystroke.modifiers.control => { chat.selection = 0..chat.input.len(); cx.notify(); }
                    "left" | "right" | "home" | "end" => {
                        let cursor = match event.keystroke.key.as_str() {
                            "home" => 0, "end" => chat.input.len(),
                            "left" => chat.input[..chat.selection.start].char_indices().next_back().map_or(0, |(i,_)| i),
                            _ => chat.input[chat.selection.end..].chars().next().map_or(chat.input.len(), |c| chat.selection.end+c.len_utf8()),
                        };
                        chat.selection = cursor..cursor;
                        chat.reset_caret();
                        cx.notify();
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
                .when(self.compact, |header| header.child(div().id("close").cursor_pointer().px_2().child(t("关闭", "Close"))
                    .on_click(cx.listener(|_, _, _, cx| cx.quit())))))
            .when(!self.compact, |root| root.child(div().flex().gap_2()
                .child(div().flex_1().rounded_md().bg(text.opacity(0.05)).p_2()
                    .child(div().text_size(px(11.)).text_color(muted).child(t("最近两小时", "Last two hours")))
                    .child(div().text_size(px(14.)).child(if event_count == 0 { t("还没有新的动静", "Nothing new yet").to_owned() } else { if language.is_chinese() { format!("记录了 {event_count} 个变化") } else { format!("{event_count} changes recorded") } })))
                .child(div().flex_1().rounded_md().bg(text.opacity(0.05)).p_2()
                    .child(div().text_size(px(11.)).text_color(muted).child(t("专注时间", "Focus time")))
                    .child(div().text_size(px(14.)).child(if focus_minutes == 0 { t("准备好就开始", "Ready when you are").to_owned() } else { if language.is_chinese() { format!("已专注 {focus_minutes} 分钟") } else { format!("Focused for {focus_minutes} minutes") } })))))
            .when(self.messages.is_empty() && !self.compact, |element| element.child(
                div().rounded_lg().border_1().border_color(accent.opacity(0.25)).bg(accent.opacity(0.06)).p_4()
                    .child(div().text_size(px(16.)).child(t("我在。", "I'm here.")))
                    .child(div().mt_1().text_size(px(13.)).text_color(muted).line_height(px(21.)).child(t("可以告诉我现在在做什么，或者让我帮你整理一下今天的节奏。", "Tell me what you are working on, or let me help you shape the rest of today.")))
                    .child(div().mt_3().flex().gap_2()
                        .child(div().id("review-today").cursor_pointer().rounded_md().bg(accent.opacity(0.16)).px_3().py_2().text_size(px(12.)).child(t("回顾今天", "Review today"))
                            .on_click(cx.listener(move |chat, _, _, cx| chat.send_prompt(t("回顾一下今天的工作和进展", "Review my work and progress today"), cx))))
                        .child(div().id("plan-rest").cursor_pointer().rounded_md().bg(text.opacity(0.06)).px_3().py_2().text_size(px(12.)).child(t("帮我安排休息", "Plan a break"))
                            .on_click(cx.listener(move |chat, _, _, cx| chat.send_prompt(t("帮我安排一个合适的休息", "Help me plan a good break"), cx)))))
            ))
            .child(messages)
            .when(!self.error.is_empty(), |element| element.child(div().id("chat-error").max_h(px(40.)).overflow_y_scroll().text_color(rgb(0xe8a46e)).text_sm().child(self.error.clone())))
            .child(div().id("chat-input").rounded_lg().p_3().border_1()
                .border_color(accent.opacity(if focused { 0.75 } else { 0.3 }))
                .min_h(px(if self.compact { 40. } else { 70. })).track_focus(&self.focus).tab_index(0).cursor(CursorStyle::IBeam)
                .when(self.compact, |input| input.flex_none().p_2().max_h(px(66.)).overflow_y_scroll())
                .on_mouse_down(MouseButton::Left, cx.listener(|chat, _, window, cx| {
                    chat.focus.focus(window, cx);
                    chat.reset_caret();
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
                        if show_caret && selection.start >= offset && selection.start <= offset + line.len() {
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
                    .child(if self.busy { t("处理中…", "Working…") } else { t("发送", "Send") }).on_click(cx.listener(|chat, _, _, cx| chat.send(cx)))))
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

pub fn open(topic_key: Option<String>) {
    let compact = true;
    use gpui::{WindowBackgroundAppearance, WindowKind, layer_shell::*};
    gpui_platform::application().run(move |cx: &mut App| {
        let mut options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.),px(0.)), size: Size::new(px(560.),px(600.)) })),
            app_id: Some("anima-companion".into()),
            ..Default::default()
        };
        if compact {
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), reply_size())));
            options.titlebar = None;
            options.window_background = WindowBackgroundAppearance::Transparent;
            options.kind = WindowKind::LayerShell(LayerShellOptions {
                namespace: "anima-companion".into(), layer: Layer::Top,
                anchor: Anchor::BOTTOM | Anchor::RIGHT,
                margin: Some((px(0.), px(18.), px(22.), px(0.))),
                keyboard_interactivity: KeyboardInteractivity::OnDemand,
                ..Default::default()
            });
        }
        let opening = cx.open_window(options, move |window, cx| {
            if compact { window.resize(reply_size()); }
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            cx.new(|cx| {
                if compact {
                    // A late layer-shell configure can restore the entire output's size.
                    cx.observe_window_bounds(window, |_, window, cx| {
                        if oversized_reply(window) {
                            window.defer(cx, |window, _| {
                                if oversized_reply(window) { window.resize(reply_size()); }
                            });
                        }
                    }).detach();
                }
                cx.on_focus(&focus, window, |_, _, cx| cx.notify()).detach();
                cx.on_blur(&focus, window, |_, _, cx| cx.notify()).detach();
                cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
                let initial_topic = topic_key.clone();
                cx.spawn(async move |this, cx| {
                    let (current, history) = cx.background_executor().spawn(async move {
                        let mut history = crate::cognition::history();
                        if let Some(topic) = initial_topic.as_deref().and_then(|key| crate::initiative::current(Some(key))) {
                            history.push(json!({"role":"assistant","content":topic.detail}));
                        }
                        (mood(), history)
                    }).await;
                    let _ = this.update(cx, |chat: &mut Chat, cx| {
                        chat.mood = current;
                        // The user can already have sent a message while history loaded.
                        if chat.messages.is_empty() {
                            chat.messages = history;
                            chat.conversation.scroll_to_bottom();
                        }
                        cx.notify();
                    });
                }).detach();
                Chat {
                    mood: (if crate::language::current().is_chinese() { "平静" } else { "Calm" }, 0x7fa38d),
                    compact, topic_key, focus, input: String::new(), selection: 0..0, marked: None,
                    messages: Vec::new(), conversation: gpui::ScrollHandle::new(), blink: None, caret_visible: true, busy: false, error: String::new(),
                }
            })
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                eprintln!("Anima: {error}");
                let _ = cx.update(|cx| cx.quit());
            }
        }).detach();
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
        let bytes = range.map(|r| self.byte(r.start)..self.byte(r.end)).or(self.marked.clone()).unwrap_or(self.selection.clone());
        self.input.replace_range(bytes.clone(), text);
        let end = bytes.start + text.len();
        self.selection = end..end;
        self.reset_caret();
        self.marked = None;
        cx.notify();
    }
    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        let start = range.as_ref().map(|r| self.byte(r.start)).or(self.marked.as_ref().map(|r| r.start)).unwrap_or(self.selection.start);
        self.replace_text_in_range(range,text,window,cx);
        if !text.is_empty() { self.marked = Some(start..start+text.len()); }
    }
    fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> { Some(bounds) }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { Some(self.input.encode_utf16().count()) }
}
