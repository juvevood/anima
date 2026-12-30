use gpui::{
    App, Bounds, BoxShadow, Context, FontWeight, Size, TextAlign, TextRun, Window, WrappedLine, Pixels, Rgba, canvas,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, font,
    layer_shell::*, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba,
};
use std::{
    sync::{Arc, atomic::{AtomicI32, Ordering}},
    time::{Duration, Instant},
};

pub(crate) const WIDTH: f32 = 320.;
const PADDING_X: f32 = 10.;
const PADDING_Y: f32 = 7.;
const RIM_WIDTH: f32 = 1.;
const HEADER_HEIGHT: f32 = 20.;
const BODY_GAP: f32 = 4.;
const FOOTER_GAP: f32 = 4.;
const FOOTER_HEIGHT: f32 = 18.;
const ACTION_GAP: f32 = 6.;
const ACTION_HEIGHT: f32 = 24.;
const CARD_RADIUS: f32 = 10.;
const CONTENT_WIDTH: f32 = WIDTH - 2. * RIM_WIDTH - 2. * PADDING_X;

// Measure and paint the same shaped lines. Separate text elements can wrap
// differently from a manually measured scroll viewport, clipping the last line.
struct TextBlock {
    lines: Vec<WrappedLine>,
    line_height: Pixels,
    height: f32,
    visible_height: f32,
}

impl TextBlock {
    fn new(window: &Window, text: &str, size: f32, line_height: f32, max_lines: usize, color: Rgba) -> Self {
        let run = TextRun {
            len: text.len(),
            font: font(crate::ui_font(window)),
            color: color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines: Vec<_> = if text.is_empty() {
            Vec::new()
        } else {
            window.text_system().shape_text(
                text.to_owned().into(), px(size), &[run], Some(px(CONTENT_WIDTH)), None,
            ).map(|lines| lines.into_iter().collect()).unwrap_or_default()
        };
        // Use whole device-pixel line heights and reserve space for glyph overhang.
        let line_height = lines.iter().fold(px(line_height), |height, line| {
            height.max(line.ascent() + line.descent())
        });
        let line_height = window.pixel_snap(line_height).max(line_height);
        let count: usize = lines.iter().map(|line| line.wrap_boundaries().len() + 1).sum();
        let padding = if count > 0 { 4. } else { 0. };
        let height = (f32::from(line_height) * count as f32 + padding).ceil();
        let visible_height = (f32::from(line_height) * count.min(max_lines) as f32 + padding).ceil();
        Self { lines, line_height, height, visible_height }
    }

    fn viewport_height(&self) -> f32 { self.visible_height }

    fn element(self) -> impl IntoElement {
        let height = self.height;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let mut origin = bounds.origin + point(px(0.), px(2.));
                for line in &self.lines {
                    if let Err(error) = line.paint(origin, self.line_height, TextAlign::Left, Some(bounds), window, cx) {
                        eprintln!("Anima: text rendering failed: {error}");
                    }
                    origin.y += line.size(self.line_height).height;
                }
            },
        ).w_full().h(px(height)).flex_none()
    }
}

pub fn pulse(accent: Rgba) -> impl IntoElement {
    breathing_pulse(accent, 1., px(0.))
}

fn breathing_pulse(accent: Rgba, strength: f32, optical_offset: Pixels) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, _| {
        let amplitude = 0.48 + strength * 0.52;
        let mut stroke = gpui::PathBuilder::stroke(px(1.45 + strength * 0.55));
        let axis = bounds.origin + point(px(0.), bounds.size.height / 2. + optical_offset);
        stroke.move_to(axis + point(px(1.), px(0.)));
        for (left, displacement) in [(5., 0.), (7., -6.), (11., 6.), (13., -3.), (15., 0.), (20., 0.)] {
            stroke.line_to(axis + point(px(left), px(displacement * amplitude)));
        }
        if let Ok(path) = stroke.build() { window.paint_path(path, accent.opacity(0.65 + strength * 0.35)); }
    }).w(px(21.)).h(px(18.)).flex_none()
}

fn chart(reason: &str, accent: Rgba) -> impl IntoElement {
    let mut charts = div().flex().flex_col().gap_2();
    for line in reason.lines() {
        let bars: Vec<_> = line.chars().filter_map(|c| "▁▂▃▄▅▆▇█".chars().position(|bar| bar == c)).collect();
        if bars.is_empty() { continue; }
        let label = line.split(['▁','▂','▃','▄','▅','▆','▇','█']).next().unwrap_or("").trim();
        let mut plot = div().flex().items_end().gap(px(3.)).h(px(30.));
        for height in bars {
            plot = plot.child(div().w(px(9.)).h(px(4. + height as f32 * 3.5)).rounded(px(2.)).bg(accent.opacity(0.65)));
        }
        charts = charts.child(div().flex().items_center().justify_between().child(div().text_sm().child(label.to_owned())).child(plot));
    }
    charts
}

struct Card {
    approval: bool,
    title: String,
    body: String,
    reason: String,
    time: String,
    reason_open: bool,
    accent: u32,
    cycle: f32,
    settled: bool,
    actions: Vec<String>,
    result: Arc<AtomicI32>,
    start: Instant,
    closing: Option<Instant>,
    reason_since: Instant,
    reason_from: f32,
    background: u32,
    foreground: u32,
}

fn smooth(value: f32) -> f32 {
    // Invert the x coordinate of cubic-bezier(0.37, 0, 0.22, 1).
    let x = value.clamp(0., 1.);
    if x == 0. || x == 1. { return x; }
    let (mut low, mut high) = (0., 1.);
    for _ in 0..14 {
        let t = (low + high) / 2.;
        let inverse = 1. - t;
        let curve = 3. * inverse * inverse * t * 0.37
            + 3. * inverse * t * t * 0.22 + t * t * t;
        if curve < x { low = t; } else { high = t; }
    }
    let t = (low + high) / 2.;
    t * t * (3. - 2. * t)
}

pub(crate) fn theme() -> (u32, u32) {
    let path = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config")));
    let mut background = 0x221d1a;
    let mut foreground = 0xf5efe8;
    if let Some(contents) = path.and_then(|path| std::fs::read_to_string(path.join("ghostty/themes/noctalia")).ok()) {
        for line in contents.lines() {
            if let Some((key, value)) = line.split_once('=') {
                if let Ok(color) = u32::from_str_radix(value.trim().trim_start_matches('#'), 16) {
                    if color <= 0xffffff {
                        match key.trim() {
                            "background" => background = color,
                            "foreground" => foreground = color,
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    (background, foreground)
}

// Internal result for the pulse shortcut; callers still receive a normal dismissal.
const REPLY_WITHOUT_TOPIC: i32 = -1;

/// Present a single explicit approval request. Only the affirmative button
/// returns true. Closing or timing out the card always denies the operation.
pub fn confirm_action(title: &str, body: &str) -> bool {
    // A chat worker cannot start a second GPUI event loop in this process.
    // Keep potentially sensitive command text out of the process arguments.
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else { return false; };
    let Ok(mut child) = Command::new(exe).arg("confirm-action").stdin(Stdio::piped()).spawn() else { return false; };
    let sent = child.stdin.take().is_some_and(|pipe| serde_json::to_writer(pipe, &(title, body)).is_ok());
    child.wait().is_ok_and(|status| status.success()) && sent
}

pub fn confirmation_dialog(title: &str, body: &str) -> bool {
    show_card("alert", title, body, "Anima 请求执行可能影响系统或数据的操作。", 0,
        vec!["拒绝".into(), "允许".into()]) == 11
}

impl Card {
    fn close(&mut self, code: i32, cx: &mut Context<Self>) {
        if self.closing.is_some() { return; }
        self.result.store(code, Ordering::Relaxed);
        self.closing = Some(Instant::now());
        cx.notify();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let _ = cx.update(|cx| cx.quit());
        }).detach();
    }

    fn breath(elapsed: f32, cycle: f32, settled: bool) -> f32 {
        let (phase, rise, hold) = if settled {
            ((elapsed / cycle).clamp(0., 1.), 0.45, 0.45)
        } else {
            ((elapsed / cycle).rem_euclid(1.), 0.33, 0.42)
        };
        if phase < rise {
            smooth(phase / rise)
        } else if phase < hold {
            1.
        } else {
            let end = if settled { 0.42 } else { 0. };
            1. - (1. - end) * smooth((phase - hold) / (1. - hold))
        }
    }

    fn body_layout(&self, window: &Window) -> TextBlock {
        TextBlock::new(window, &self.body, 13., 18., if self.approval { 10 } else { 2 },
            rgb(self.background).blend(rgb(self.foreground).opacity(0.88)))
    }

    fn reason_layout(&self, window: &Window) -> TextBlock {
        TextBlock::new(window, &self.reason, 12., 17., 3,
            rgb(self.background).blend(rgb(self.foreground).opacity(0.68)))
    }

    fn chart_height(&self) -> f32 {
        self.reason.lines().filter(|line| line.chars().any(|c| "▁▂▃▄▅▆▇█".contains(c))).count() as f32 * 38.
    }

    fn reason_progress(&self) -> f32 {
        let target = if self.reason_open { 1. } else { 0. };
        self.reason_from + (target - self.reason_from) * smooth(self.reason_since.elapsed().as_secs_f32() / 0.22)
    }

    fn height(&self, body: &TextBlock, reason: &TextBlock) -> f32 {
        let body = body.viewport_height();
        let body = if body > 0. { body + BODY_GAP } else { 0. };
        let reason = (21. + reason.viewport_height() + self.chart_height()) * self.reason_progress();
        let actions = if self.actions.is_empty() {
            0.
        } else {
            ACTION_GAP + self.actions.len().div_ceil(2) as f32 * (ACTION_HEIGHT + ACTION_GAP)
        };
        16. + 2. * RIM_WIDTH + 2. * PADDING_Y + HEADER_HEIGHT + body + FOOTER_GAP + FOOTER_HEIGHT + reason + actions
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.body_layout(window);
        let reason = self.reason_layout(window);
        let body_scrollable = body.height > body.visible_height;
        let height = self.height(&body, &reason);
        // The initial layer-shell configure can supersede the resize requested during window creation.
        if (f32::from(window.viewport_size().height) - height).abs() > 1. {
            window.on_next_frame(move |window, _| window.resize(Size::new(px(WIDTH + 16.), px(height))));
        }
        let accent = rgb(self.accent);
        let elapsed = self.start.elapsed().as_secs_f32();
        let strength = Self::breath(elapsed, self.cycle, self.settled);
        let rim = if self.settled { 0.35 + 0.65 * strength } else { 0.12 + 0.88 * strength };
        let halo = 0.04 + 0.44 * strength;
        let shift = 12. * strength - 6.;
        let entrance = smooth(elapsed / 0.24);
        let opacity = self.closing.map_or(entrance, |start| 1. - smooth(start.elapsed().as_secs_f32() / 0.18));
        let foreground = rgb(self.foreground);
        let muted = rgb(self.background).blend(foreground.opacity(0.68));
        if !self.settled || elapsed < self.cycle || self.closing.is_some()
            || self.reason_since.elapsed() < Duration::from_millis(220) {
            window.request_animation_frame();
        }
        let base = rgb(self.background);
        let button_fill = base.blend(foreground.opacity(0.06));
        // Explicit rows keep the measured height stable even with long action labels.
        let mut buttons = div().flex().flex_col().gap(px(ACTION_GAP));
        for (row_index, labels) in self.actions.chunks(2).enumerate() {
            let mut row = div().flex().justify_end().gap(px(ACTION_GAP));
            let max_width = if labels.len() == 1 { CONTENT_WIDTH } else { (CONTENT_WIDTH - ACTION_GAP) / 2. };
            for (column, label) in labels.iter().enumerate() {
                let index = row_index * 2 + column;
                row = row.child(
                    div().id(("action", index)).flex_none()
                        .min_w(px(48.)).max_w(px(max_width)).h(px(ACTION_HEIGHT)).px(px(11.))
                        .flex().items_center().justify_center().cursor_pointer()
                        .rounded(px(5.)).border_1().border_color(rgba(0))
                        .bg(button_fill).text_size(px(12.)).text_color(foreground)
                        .hover(|style| style.bg(button_fill.blend(accent.opacity(0.20)))
                            .border_color(accent.opacity(0.65)))
                        .active(|style| style.bg(button_fill.blend(accent.opacity(0.34))))
                        .child(div().min_w_0().text_ellipsis().child(label.clone()))
                        .on_click(cx.listener(move |card, _, _, cx| {
                            card.close(10 + index as i32, cx);
                        })),
                );
            }
            buttons = buttons.child(row);
        }

        let border_base = base.blend(foreground.opacity(0.15));
        div().size_full().p(px(8.)).opacity(opacity).child(
            // The gradient surround forms the illuminated breathing rim.
            div().size_full().rounded(px(CARD_RADIUS)).p(px(RIM_WIDTH))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(border_base.blend(accent.opacity(rim)), 0.),
                    linear_color_stop(border_base.blend(accent.opacity(rim * 0.65)), 1.),
                ))
                .shadow(vec![
                    BoxShadow::new(px(0.), px(4.), rgba(0x100c0a66).into()).blur_radius(px(8.)),
                    BoxShadow::new(px(0.), px(0.), accent.opacity(rim * 0.55).into()).blur_radius(px(5. + rim * 3.)),
                ])
                .child(
                    div().size_full().rounded(px(CARD_RADIUS - RIM_WIDTH)).overflow_hidden()
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(base.blend(accent.opacity(halo * 0.7)), 0.),
                            linear_color_stop(base, 0.90 + shift / WIDTH),
                        ))
                        .font_family(crate::ui_font(window)).text_color(foreground)
                        .px(px(PADDING_X)).py(px(PADDING_Y)).flex().flex_col()
                        .child(
                            div().h(px(HEADER_HEIGHT)).flex_none().flex().items_center().gap(px(7.))
                                .child(div().id("talk").h(px(HEADER_HEIGHT)).flex_none().flex().items_center()
                                    .cursor_pointer().child(breathing_pulse(accent, strength, window.pixel_snap(px(1.33))))
                                    .on_click(cx.listener(|card, _, _, cx| {
                                        if std::env::var_os("ANIMA_TOPIC").is_some() {
                                            card.close(10, cx);
                                        } else {
                                            card.close(REPLY_WITHOUT_TOPIC, cx);
                                        }
                                    })))
                                .child(div().flex_1().min_w_0().text_size(px(14.)).line_height(px(HEADER_HEIGHT))
                                    .font_weight(FontWeight::BOLD).text_color(accent)
                                    .text_ellipsis().child(self.title.clone()))
                                .child(div().flex_none().text_size(px(12.))
                                    .text_color(foreground.opacity(0.62))
                                    .child(self.time.clone())),
                        )
                        .when(!self.body.is_empty(), |element| element.child(
                            div().id("body").mt(px(BODY_GAP)).h(px(body.viewport_height())).flex_none()
                                .overflow_y_scroll().overflow_x_hidden()
                                .child(body.element()),
                        ))
                        .when(!self.actions.is_empty(), |element| element.child(
                            buttons.mt(px(ACTION_GAP)).mb(px(ACTION_GAP)).flex_none(),
                        ))
                        .child(
                            div().mt(px(FOOTER_GAP)).h(px(FOOTER_HEIGHT)).flex_none().flex().items_center().justify_between()
                                .text_size(px(12.)).text_color(muted)
                                .child(div().id("why").cursor_pointer()
                                    .child(if self.reason_open { "收起原因" } else { "为什么提醒" })
                                    .hover(|style| style.text_color(foreground))
                                    .on_click(cx.listener(|card, _, _, cx| {
                                        card.reason_from = card.reason_progress();
                                        card.reason_open = !card.reason_open;
                                        card.reason_since = Instant::now();
                                        // Rendering schedules the animation frames after this state change.
                                        cx.notify();
                                    })))
                                .when(body_scrollable, |element| element.child(div().text_size(px(11.)).child("滚动阅读")))
                                .child(div().id("dismiss").cursor_pointer().child("知道了")
                                    .hover(|style| style.text_color(foreground))
                                    .on_click(cx.listener(move |card, _, _, cx| {
                                        card.close(2, cx);
                                    }))),
                        )
                        .when(self.reason_progress() > 0.001, |element| element.child(
                            div().mt(px(10. * self.reason_progress())).pt(px(10. * self.reason_progress())).opacity(self.reason_progress()).border_t_1()
                                .border_color(rgb(0xfff0e0).opacity(0.09))
                                .child(div().id("reason").h(px(reason.viewport_height())).flex_none()
                                    .overflow_y_scroll().overflow_x_hidden()
                                    .child(reason.element()))
                                .child(chart(&self.reason, accent)),
                        )),
                ),
        )
    }
}

pub fn popup(mood: &str, title: &str, body: &str, source: &str, timeout: u64, actions: Vec<String>) -> i32 {
    if !actions.is_empty() && std::env::var_os("ANIMA_HISTORY_RECORDED").is_none() {
        if let Err(error) = crate::memory::append_notification(source, title, body) {
            eprintln!("Anima notification history: {error}");
        }
    }
    let reason = format!("来自 {} 的系统通知。", if source.is_empty() { "未知应用" } else { source });
    show_card(mood, title, body, &reason, timeout, actions)
}

pub fn show_card(mood: &str, title: &str, body: &str, reason: &str, timeout: u64, actions: Vec<String>) -> i32 {
    run_card(mood, title, body, reason, timeout, actions, false)
}

pub fn approval_card(body: &str, reason: &str) -> i32 {
    // Approval commands and working directories can contain secrets.
    let title = "Codex 请求授权";
    if let Err(error) = crate::memory::append_notification("codex-approve", title, "请求执行 Bash 命令（已隐藏命令和工作目录）") {
        eprintln!("Anima notification history: {error}");
    }
    run_card("alert", title, body, reason, 0,
        vec!["终端处理".into(), "允许一次".into(), "拒绝".into()], true)
}

fn run_card(mood: &str, title: &str, body: &str, reason: &str, timeout: u64, actions: Vec<String>, approval: bool) -> i32 {
    if std::env::var_os("ANIMA_SOUND_DIR").is_some() && std::env::var_os("ANIMA_MUTE").is_none() {
        let sound = match mood { "joy" => "complete.oga", "alert" | "urgent" => "dialog-warning.oga", "care" => "message.oga", _ => "" };
        if !sound.is_empty() {
            let path = std::path::PathBuf::from(std::env::var_os("ANIMA_SOUND_DIR").unwrap()).join(sound);
            // PipeWire pw-play expects PCM; use the desktop sound player through canberra.
            let _ = std::process::Command::new("canberra-gtk-play").args(["--file"]).arg(path).spawn();
        }
    }
    let (accent, cycle, settled) = match mood {
        "alert" => (0xd96b52, 3.8, false),
        "joy" => (0xeab875, 1.4, true),
        "care" => (0xe8a46e, 3.6, false),
        "night" => (0xa69acb, 5.0, false),
        "urgent" => (0xef806c, 2.4, false),
        _ => (0x7fa38d, 4.2, false),
    };
    let result = Arc::new(AtomicI32::new(0));
    let (background, foreground) = theme();
    let auto_close = actions.is_empty() && timeout > 0;
    let card = Card {
        approval,
        title: title.into(), body: body.into(), reason: reason.into(),
        time: chrono::Local::now().format("%H:%M").to_string(), reason_open: false, accent, cycle,
        settled, actions, result: result.clone(), start: Instant::now(),
        closing: None, reason_since: Instant::now(), reason_from: 0., background, foreground,
    };
    let status = result.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        let window = cx.open_window(
            WindowOptions {
                titlebar: None,
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(0.), px(0.)),
                    size: Size::new(px(WIDTH + 16.), px(150.)),
                })),
                app_id: Some("anima".into()),
                window_background: WindowBackgroundAppearance::Transparent,
                kind: WindowKind::LayerShell(LayerShellOptions {
                    namespace: "anima-notification".into(),
                    layer: Layer::Top,
                    anchor: Anchor::TOP | Anchor::RIGHT,
                    margin: Some((px(22.), px(18.), px(0.), px(0.))),
                    keyboard_interactivity: KeyboardInteractivity::None,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let body = card.body_layout(window);
                if card.approval && (body.lines.is_empty() || body.height > body.visible_height) {
                    cx.quit();
                }
                let height = card.height(&body, &card.reason_layout(window));
                window.resize(Size::new(px(WIDTH + 16.), px(height)));
                cx.new(|_| card)
            },
        );
        cx.spawn(async move |cx| {
        let window = match window.await {
            Ok(window) => window,
            Err(error) => {
            eprintln!("Anima: {error}");
            status.store(4, Ordering::Relaxed);
            let _ = cx.update(|cx| cx.quit());
            return;
            }
        };
        if auto_close {
            cx.background_executor().timer(Duration::from_millis(timeout)).await;
            let _ = cx.update(|cx| window.update(cx, |card, _, cx| card.close(0, cx)));
        }
        }).detach();
    });
    // Avoid mapping the reply while the notification layer is fading out.
    let code = result.load(Ordering::Relaxed);
    if approval { return code; }
    if code == REPLY_WITHOUT_TOPIC {
        crate::companion::launch(None);
        return 0;
    }
    if code == 10 {
        if let Ok(key) = std::env::var("ANIMA_TOPIC") {
            crate::companion::launch((!key.is_empty()).then_some(key));
        }
    }
    code
}

pub fn show(mood: &str, title: &str, body: &str, source: &str) {
    show_card(mood, title, body, source, 18000, Vec::new());
}

#[cfg(test)]
mod tests {
    use super::Card;

    #[test]
    fn pulse_and_rim_share_a_bounded_cycle() {
        for cycle in [2.4, 3.6, 3.8, 4.2, 5.] {
            assert_eq!(Card::breath(0., cycle, false), 0.);
            assert_eq!(Card::breath(cycle * 0.4, cycle, false), 1.);
            assert_eq!(Card::breath(cycle, cycle, false), 0.);
            for step in 0..200 {
                assert!((0.0..=1.0).contains(&Card::breath(step as f32 * 0.05, cycle, false)));
            }
        }
        assert_eq!(Card::breath(1.4, 1.4, true), Card::breath(10., 1.4, true));
    }
}
