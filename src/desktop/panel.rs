//! Native control window. The preview and the desktop overlay share subtitle preferences.
use super::{Controls, Engine, Translator, caption_strip};
use rune::{Align, Cx, El, Icon, Pixels, SurfaceFit, TextStyle, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, SegmentedControl,
    Select, SelectOption, State,
};
use rune_theme_opencode::icons as ic;

static SUN: Icon = Icon {
    name: "sun",
    view: 24.,
    body: r#"<path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};
static MOON: Icon = Icon {
    name: "moon",
    view: 24.,
    body: r#"<path d="M21 14A9 9 0 0 1 10 3a9 9 0 1 0 11 11Z" stroke="currentColor" stroke-width="1.6"/>"#,
};
static PLAY: Icon = Icon {
    name: "play",
    view: 24.,
    body: r#"<path d="M6 4v16l13-8Z" fill="currentColor"/>"#,
};
static SOUND: Icon = Icon {
    name: "audio",
    view: 24.,
    body: r#"<path d="M3 10v4m4-8v12m5-15v18m5-14v10m4-7v4" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>"#,
};
static TYPE: Icon = Icon {
    name: "type",
    view: 24.,
    body: r#"<path d="M2 7V5h13v2M8.5 5v14m-3 0h6M14 12v-1h8v1m-4-1v8m-2 0h4" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

pub(super) fn landscape() -> Pixels {
    let (w, h, bytes) = rune::image::raster_rgba_contain(
        include_bytes!("../../assets/sky.jpg"),
        1200,
        420,
        rune::image::ImageLimits::new(),
    )
    .expect("embedded preview landscape");
    Pixels::from_rgba(w, h, bytes)
}

fn title(k: &Kit, name: &str) -> El {
    text(name.to_owned())
        .font(TextStyle::new(14., 500.))
        .color(k.c.text_base)
}

fn heading(s: &Controls, k: &Kit) -> El {
    let (status, dot) = match &s.running {
        None if s.error.is_some() => ("Check setup", k.c.danger.icon),
        None => ("Ready", k.c.icon_faint),
        Some(r) if r.cancel.is_none() => ("Stopping", k.c.warning.icon),
        Some(r) if r.demo => ("Preview", k.c.success.icon),
        Some(_) => ("Running", k.c.success.icon),
    };
    row()
        .w_full()
        .h(60.)
        .center_y()
        .gap(9.)
        .child(icon(&SOUND, 23.).color(k.c.text_base))
        .child(
            text("LiveSubs")
                .font(TextStyle::new(17., 620.))
                .color(k.c.text_base),
        )
        .child(el().grow(1.))
        .child(el().size(7., 7.).radius(4.).fill(dot))
        .child(
            text(status)
                .font(TextStyle::new(12., 500.))
                .color(k.c.text_muted),
        )
        .child(
            IconButton::new(if s.dark { &SUN } else { &MOON })
                .variant(IconButtonVariant::Ghost)
                .label(if s.dark {
                    "Use light theme"
                } else {
                    "Use dark theme"
                })
                .on_press(|s: &mut Controls| s.dark = !s.dark)
                .build(k)
                .key("theme"),
        )
}

fn preview(s: &Controls, k: &Kit) -> El {
    let actions = row()
        .w_full()
        .center_y()
        .gap(6.)
        .child(title(k, "Subtitle preview"))
        .child(el().grow(1.))
        .child(
            Button::new("Test overlay")
                .icon(&ic::EYE)
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(s.running.is_some())
                .on_press(|s: &mut Controls| s.launch(true))
                .build(k)
                .key("preview"),
        )
        .child(
            IconButton::new(if s.expanded {
                &ic::COLLAPSE
            } else {
                &ic::EXPAND
            })
            .variant(IconButtonVariant::Ghost)
            .label(if s.expanded {
                "Shrink preview"
            } else {
                "Expand preview"
            })
            .on_press(|s: &mut Controls| s.expanded = !s.expanded)
            .build(k)
            .key("expand"),
        );
    let size = f32::from(s.opts.font_size);
    col().w_full().grow(1.).pb(8.).gap(6.).child(actions).child(
        col()
            .w_full()
            .grow(1.)
            .radius(8.)
            .key("landscape")
            .fill(k.c.bg_deep)
            .pixels_fit(&s.landscape, SurfaceFit::Fill)
            .pb(16.)
            .items_center()
            .justify_end()
            .child(
                col()
                    .key("sample")
                    .child(caption_strip("Look at the night sky.", size, 0.74).backdrop_blur(12.)),
            ),
    )
}

fn setting(k: &Kit, glyph: &'static Icon, name: &str, control: El) -> El {
    row()
        .w_full()
        .h(48.)
        .center_y()
        .gap(9.)
        .child(icon(glyph, 17.).color(k.c.icon_muted))
        .child(title(k, name))
        .child(el().grow(1.))
        .child(control)
}

fn rule(k: &Kit) -> El {
    el().w_full().h(1.).fill(k.c.border_base)
}

fn settings(s: &Controls, k: &Kit, layer: &mut Vec<El>) -> El {
    let locked = s.running.is_some();
    let state = if locked { State::Disabled } else { State::Rest };
    let speech = SegmentedControl::new(
        &["On device", "Fish Audio"],
        Some(usize::from(s.opts.stt == Engine::Fish)),
    )
    .label("Transcription")
    .segment_key(0, "local")
    .segment_key(1, "fish")
    .segment_state(0, state)
    .segment_state(1, state)
    .fit()
    .on_pick(|s: &mut Controls, i, _| {
        s.error = None;
        s.opts.stt = if i == 0 { Engine::Local } else { Engine::Fish };
    })
    .build(k);
    let current = match s.opts.translator {
        Translator::Google => "google",
        Translator::Local => "local",
        Translator::None => "off",
        Translator::Auto => unreachable!("hybrid translation is CLI only"),
    };
    let translation = Select::options(
        "translation",
        &[
            SelectOption::new("off", "Off"),
            SelectOption::new("google", "Auto → English · Google"),
            SelectOption::new("local", "Japanese → English · Offline"),
        ],
    )
    .label("Translation")
    .width(235.)
    .current(Some(current))
    .open(s.translation_open)
    .disabled(locked)
    .on_toggle(|s: &mut Controls| s.translation_open = !s.translation_open)
    .on_close(|s: &mut Controls| s.translation_open = false)
    .on_choose(|s: &mut Controls, value, _| {
        s.translate_with(match value {
            "google" => Translator::Google,
            "local" => Translator::Local,
            _ => Translator::None,
        })
    })
    .build(k, layer);
    let rows = col()
        .w_full()
        .py(8.)
        .child(setting(k, &SOUND, "Transcription", speech))
        .child(rule(k))
        .child(setting(k, &ic::GLOBE, "Translation", translation));
    let size = s.opts.font_size;
    let stepper = row()
        .center_y()
        .padding(2.)
        .radius(8.)
        .fill(k.c.layer_01)
        .child(
            IconButton::new(&ic::MINUS)
                .variant(IconButtonVariant::Ghost)
                .label("Smaller subtitles")
                .disabled(locked || size <= 10)
                .on_press(|s: &mut Controls| {
                    s.opts.font_size = s.opts.font_size.saturating_sub(2).max(10)
                })
                .build(k)
                .key("smaller"),
        )
        .child(
            text(format!("{size} px"))
                .font(TextStyle::new(13., 500.))
                .color(k.c.text_base)
                .align(Align::Center)
                .w(56.),
        )
        .child(
            IconButton::new(&ic::PLUS)
                .variant(IconButtonVariant::Ghost)
                .label("Larger subtitles")
                .disabled(locked || size >= 64)
                .on_press(|s: &mut Controls| s.opts.font_size = (s.opts.font_size + 2).min(64))
                .build(k)
                .key("larger"),
        );
    rows.child(rule(k))
        .child(setting(k, &TYPE, "Subtitle size", stepper))
}

fn footer(s: &Controls, k: &Kit) -> El {
    let cloud = s.opts.stt == Engine::Fish || s.opts.translator == Translator::Google;
    let running = s.running.is_some();
    let action_title = match &s.running {
        Some(r) if r.cancel.is_none() => "Stopping…",
        Some(r) if r.demo => "Stop preview",
        Some(_) => "Stop subtitles",
        None => "Start subtitles",
    };
    let action = Button::new(action_title)
        .icon(if running { &ic::STOP } else { &PLAY })
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::Large)
        .disabled(s.running.as_ref().is_some_and(|r| r.cancel.is_none()))
        .on_press(Controls::toggle)
        .build(k)
        .key("toggle");
    let (message, glyph, color) = if let Some(error) = &s.error {
        (error.as_str(), &ic::INFO, k.c.danger.icon)
    } else if cloud {
        (s.notice(), &ic::CLOUD_UPLOAD, k.c.icon_muted)
    } else {
        (s.notice(), &ic::SHIELD, k.c.icon_muted)
    };
    row()
        .h(76.)
        .w_full()
        .gap(10.)
        .center_y()
        .child(icon(glyph, 17.).color(color))
        .child(
            text(message.to_owned())
                .w(337.)
                .wrap()
                .max_lines(3)
                .font(TextStyle::new(13., 450.))
                .color(if s.error.is_some() {
                    color
                } else {
                    k.c.text_muted
                }),
        )
        .child(el().grow(1.))
        .child(action)
}

pub(super) fn view(s: &Controls, _: &mut Cx<Controls>) -> El {
    let k = rune_theme_opencode::kit(s.dark);
    let mut layer = Vec::new();
    let body = col()
        .px(21.)
        .fill(k.c.bg_base)
        .child(heading(s, k))
        .child(preview(s, k))
        .children((!s.expanded).then(|| settings(s, k, &mut layer)))
        .child(rule(k))
        .child(footer(s, k));
    rune_kit::root(body, layer)
}
