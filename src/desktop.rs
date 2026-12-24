//! The UI owns the window and the overlay. All capture and model work runs off the UI thread.
use crate::{
    options::{Engine, Options, Translator},
    session::{self, Caption},
};
use anyhow::Result;
use clap::Parser;
use rune::{
    Align, App, AppHandle, AppSpec, Color, Cx, El, OverlayHandle, OverlayInput, OverlayOptions,
    OverlaySpec, ScreenEdge, SystemMaterial, TextStyle, WindowOptions, col, text,
};
use std::thread;
use tokio::sync::oneshot;

mod panel;
use panel::view;
const SIZE: (f32, f32) = (590., 548.);

#[derive(Default)]
struct Subtitle {
    caption: Caption,
    size: f32,
}

fn label_color(value: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(value.into())
        .font(TextStyle::new(size, weight))
        .color(color)
}

fn recent_words(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let start = text
        .char_indices()
        .nth(count - (max_chars - 1))
        .map(|(index, _)| index)
        .unwrap_or(0);
    let tail = &text[start..];
    let tail = tail
        .find(char::is_whitespace)
        .map(|index| tail[index..].trim_start())
        .filter(|tail| !tail.is_empty())
        .unwrap_or(tail);
    format!("…{tail}")
}

const CAPTION_TINT: u32 = 0x161616;
const CAPTION_BORDER: u32 = 0xb0b0b0;

/// Use the same typography and tint in the preview and live overlay.
fn caption_strip(value: &str, size: f32, scale: f32) -> El {
    let theme = rune_theme_opencode::kit(true);
    let max_chars = (56. * 22. / size).round().clamp(12., 56.) as usize;
    col()
        .key("lines")
        .items_start()
        .w(680. * scale)
        .px(16. * scale)
        .py(7. * scale)
        .radius(8. * scale)
        .fill(Color::srgb(CAPTION_TINT).alpha(0.70))
        .border(1., Color::srgb(CAPTION_BORDER).alpha(0.22))
        .child(
            label_color(
                recent_words(value, max_chars),
                size * scale,
                550.,
                theme.c.text_base,
            )
            .key("caption")
            .align(Align::Start)
            .w_full()
            .truncate_head(),
        )
}

fn subtitle(s: &Subtitle, _: &mut Cx<Subtitle>) -> El {
    col()
        .w_full()
        .h_full()
        .items_center()
        .justify_end()
        // Drafts arrive several times a second. Never animate their text or reflow.
        .instant_changes()
        .child(caption_strip(&s.caption.main, s.size, 1.).system_material(SystemMaterial::Glass))
}

fn render(overlay: &OverlayHandle<Subtitle>, caption: Option<Caption>, size: u8) {
    if let Some(caption) = caption {
        overlay.update(move |s, _| {
            s.caption = caption;
            s.size = size as f32;
        });
        overlay.show();
    } else {
        overlay.hide();
    }
}

#[cfg(target_os = "linux")]
fn check_display() -> Result<()> {
    use anyhow::Context;
    use wayland_client::{
        Connection, Dispatch, QueueHandle,
        globals::{GlobalListContents, registry_queue_init},
        protocol::wl_registry,
    };
    struct Probe;
    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Probe {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    let connection = Connection::connect_to_env()
        .context("Wayland is unavailable. Use --no-overlay for terminal captions.")?;
    let (list, _) = registry_queue_init::<Probe>(&connection)?;
    if !list
        .contents()
        .with_list(|globals| globals.iter().any(|g| g.interface == "zwlr_layer_shell_v1"))
    {
        anyhow::bail!("This desktop does not support Wayland layer-shell. Try --no-overlay.");
    }
    Ok(())
}

pub fn open(opts: Options, controls: bool) -> Result<()> {
    #[cfg(target_os = "linux")]
    check_display()?;
    rune::set_app_id("livesubs");
    let mut app = App::new(AppSpec {
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        ..AppSpec::new("LiveSubs", SIZE, Controls::new, view)
    })
    .window_options(
        WindowOptions::default()
            .min_size(SIZE)
            .max_size(SIZE)
            .resizable(false),
    )
    .args(Vec::new());
    let overlay = app.overlay(
        OverlaySpec::new("livesubs", (980., 360.), subtitle)
            .edge(ScreenEdge::Bottom)
            .margin(52.)
            .align(Align::Center)
            .options(OverlayOptions {
                input: OverlayInput::None,
                ..Default::default()
            }),
        Subtitle::default(),
    );
    let window = app.handle();
    if controls {
        app.init(move || Controls {
            handles: Some((window, overlay)),
            ..Controls::new()
        })
        .run();
        return Ok(());
    }
    let (cancel, stop) = oneshot::channel();
    let worker = thread::spawn(move || {
        let size = opts.font_size;
        let result = session::run(opts, stop, |c| render(&overlay, c, size));
        window.quit();
        result
    });
    app.windowless().run();
    drop(cancel);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Subtitle worker stopped unexpectedly"))?
}

struct Running {
    cancel: Option<oneshot::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    demo: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.take();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct Controls {
    opts: Options,
    handles: Option<(AppHandle<Controls>, OverlayHandle<Subtitle>)>,
    running: Option<Running>,
    error: Option<String>,
    dark: bool,
    expanded: bool,
    translation_open: bool,
    landscape: rune::Pixels,
}

impl Controls {
    fn new() -> Self {
        Self {
            opts: Options::parse_from(["livesubs", "--stt", "fish", "--translator", "google"]),
            handles: None,
            running: None,
            error: None,
            dark: true,
            expanded: false,
            translation_open: false,
            landscape: panel::landscape(),
        }
    }

    fn launch(&mut self, demo: bool) {
        if self.running.is_some() {
            return;
        }
        let Some((window, overlay)) = self.handles.clone() else {
            return;
        };
        let mut opts = self.opts.clone();
        opts.demo = demo;
        opts.show_source = false;
        if opts.stt == Engine::Fish {
            opts.silence_ms = 400;
        }
        self.translation_open = false;
        let (cancel, stop) = oneshot::channel();
        self.error = None;
        let worker = thread::spawn(move || {
            let size = opts.font_size;
            let result = session::run(opts, stop, |c| render(&overlay, c, size));
            overlay.hide();
            window.update(move |ui, _| {
                ui.running = None;
                ui.error = result.err().map(|e| format!("{e:#}"));
            });
        });
        self.running = Some(Running {
            cancel: Some(cancel),
            worker: Some(worker),
            demo,
        });
    }

    fn toggle(&mut self) {
        if let Some(running) = &mut self.running {
            running.cancel.take();
        } else {
            self.launch(false);
        }
    }

    fn translate_with(&mut self, translator: Translator) {
        self.translation_open = false;
        self.error = None;
        self.opts.translator = translator;
        self.opts.src = if translator == Translator::Local {
            "ja"
        } else {
            "auto"
        }
        .into();
    }

    fn notice(&self) -> &'static str {
        match (self.opts.stt, self.opts.translator) {
            (Engine::Fish, Translator::Google) => {
                "Fish Audio receives system audio and detects the language. Google translates the text."
            }
            (Engine::Fish, _) => "System audio goes to Fish Audio. An API key is required.",
            (_, Translator::Google) => {
                "Audio stays on this device. Google translates the text into English."
            }
            (_, Translator::Local) => "Offline Japanese to English requires the Argos model.",
            _ => "Audio and text stay on this device.",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn click(ui: &mut Runtime<Controls>, key: &str) {
        let (x, y) = ui.find(key).unwrap_or_else(|| panic!("Missing {key}"));
        assert!(
            x > 0. && y > 0. && x < SIZE.0 && y < SIZE.1,
            "{key} outside window"
        );
        ui.pointer_move(x, y);
        ui.pointer_down(x, y);
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
    }

    #[test]
    fn controls_start_with_cloud_defaults_and_accept_pointer_input() {
        let mut ui = Runtime::new(Controls::new(), view, SIZE, Env::default());
        ui.frame(0.);
        assert_eq!(ui.state.opts.stt, Engine::Fish);
        assert_eq!(ui.state.opts.translator, Translator::Google);
        assert_eq!(ui.state.opts.src, "auto");
        assert!(ui.find("sample-original").is_none());
        for key in [
            "larger",
            "theme",
            "expand",
            "expand",
            "local",
            "fish",
            "translation-trigger",
        ] {
            click(&mut ui, key);
        }
        assert!(ui.state.translation_open);
        click(&mut ui, "translation-option-google");
        assert!(!ui.state.translation_open);
        assert_eq!(ui.state.opts.translator, Translator::Google);
        assert_eq!(ui.state.opts.src, "auto");
        assert!(ui.find("original-switch").is_none());
        assert!(!ui.state.opts.show_source);
        assert_eq!(ui.state.opts.font_size, 24);
        assert!(!ui.state.dark);
        assert_eq!(ui.state.opts.stt, Engine::Fish);
    }

    #[test]
    fn switching_from_offline_to_google_clears_japanese_hint() {
        let mut s = Controls::new();
        s.opts.stt = Engine::Fish;
        s.translate_with(Translator::Local);
        assert_eq!(s.opts.src, "ja");
        s.translate_with(Translator::Google);
        assert_eq!(s.opts.src, "auto");
        assert_eq!(s.opts.dst, "en");
        assert!(s.notice().contains("Fish Audio") && s.notice().contains("Google"));
        let mut ui = Runtime::new(s, view, SIZE, Env::default());
        ui.frame(0.);
        assert!(ui.find("original-switch").is_none());
        assert!(ui.find("sample-original").is_none());
    }

    #[test]
    fn large_single_line_preview_fits_and_capture_locks_settings() {
        let mut s = Controls::new();
        s.translate_with(Translator::Google);
        s.opts.show_source = false;
        s.opts.font_size = 64;
        let mut ui = Runtime::new(s, view, SIZE, Env::default());
        ui.frame(0.);
        let rect = |key: &str| {
            ui.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let preview_lines = ui
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("lines"))
            .unwrap();
        assert_eq!(preview_lines.backdrop_blur, 12.);
        assert_eq!(preview_lines.fill, Color::srgb(CAPTION_TINT).alpha(0.70));
        assert_eq!(
            preview_lines.border_color,
            Some(Color::srgb(CAPTION_BORDER).alpha(0.22))
        );
        let preview_caption = ui
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("caption"))
            .unwrap();
        assert!(!preview_caption.wrap);
        let [x, y, w, h] = rect("sample");
        let [left, top, width, height] = rect("landscape");
        let [_, button_y, _, button_height] = rect("preview");
        assert!(x >= left && x + w <= left + width);
        assert!(
            y >= button_y + button_height && y + h <= top + height,
            "sample {y} + {h}, landscape {top} + {height}, button {button_y} + {button_height}"
        );
        click(&mut ui, "larger");
        assert_eq!(ui.state.opts.font_size, 64);
        ui.update(|s, _| {
            s.running = Some(Running {
                cancel: Some(oneshot::channel().0),
                worker: None,
                demo: false,
            });
        });
        ui.frame(1. / 60.);
        for key in ["fish", "translation-trigger", "smaller"] {
            click(&mut ui, key);
        }
        assert_eq!(ui.state.opts.stt, Engine::Fish);
        assert!(!ui.state.translation_open);
        assert!(!ui.state.opts.show_source);
        assert_eq!(ui.state.opts.font_size, 64);
        click(&mut ui, "toggle");
        assert!(ui.state.running.as_ref().unwrap().cancel.is_none());
    }

    #[test]
    fn overlay_uses_the_opencode_theme() {
        let mut ui = Runtime::new(
            Subtitle {
                caption: Caption {
                    original: Some("मूल पाठ".into()),
                    main: "Current phrase.".into(),
                },
                size: 22.,
            },
            subtitle,
            (980., 360.),
            Env::default(),
        );
        ui.frame(0.);
        let elements = ui.elements();
        let theme = rune_theme_opencode::kit(true);
        let card = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("lines"))
            .unwrap();
        let caption = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("caption"))
            .unwrap();
        assert_eq!(card.fill, Color::srgb(CAPTION_TINT).alpha(0.70));
        assert_eq!(
            card.border_color,
            Some(Color::srgb(CAPTION_BORDER).alpha(0.22))
        );
        assert_eq!(card.inset, [16., 7., 16., 7.]);
        let materials = ui.system_materials();
        assert_eq!(materials.len(), 1);
        assert_eq!(materials[0].material, SystemMaterial::Glass);
        for (got, want) in materials[0].rect.into_iter().zip(card.rect) {
            assert!((got - want).abs() <= 1.0, "material rect {got} != {want}");
        }
        assert!(materials[0].continuous);
        assert!(
            elements
                .iter()
                .all(|e| e.key.as_deref() != Some("original"))
        );
        assert_eq!(caption.text_color, Some(theme.c.text_base));
    }

    #[test]
    fn caption_card_is_centered_with_a_compact_reading_column() {
        let mut ui = Runtime::new(
            Subtitle {
                caption: Caption {
                    original: Some("मूल पाठ".into()),
                    main: "A short current phrase.".into(),
                },
                size: 22.,
            },
            subtitle,
            (980., 360.),
            Env::default(),
        );
        ui.frame(0.);
        let block = ui
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("lines"))
            .unwrap()
            .target;
        assert_eq!(block[2], 680., "reading column should be compact");
        assert!(
            (block[0] + block[2] / 2. - 490.).abs() < 0.01,
            "caption card should stay centered"
        );
    }

    #[test]
    fn growing_drafts_land_immediately_without_moving_the_reading_anchor() {
        let mut ui = Runtime::new(
            Subtitle {
                caption: Caption {
                    original: Some("मूल पाठ स्थिर रहता है।".into()),
                    main: "Current phrase.".into(),
                },
                size: 22.,
            },
            subtitle,
            (980., 360.),
            Env::default(),
        );
        ui.frame(0.);
        let element = |ui: &Runtime<Subtitle>, key: &str| {
            ui.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
        };
        let before = element(&ui, "caption").target;
        let before_block = element(&ui, "lines").target;
        ui.update(|s, _| {
            s.caption.main =
                "Current phrase with several more words arriving in the streaming draft.".into();
        });
        ui.frame(0.5);
        let caption = element(&ui, "caption");
        let block = element(&ui, "lines").target;
        assert!(!caption.moving, "draft text is still animating");
        assert_eq!(caption.opacity, 1.);
        assert_eq!(caption.rect, caption.target, "draft text has not landed");
        assert!(
            (before[0] - caption.target[0]).abs() < 0.01,
            "reading anchor moved from {} to {}",
            before[0],
            caption.target[0]
        );
        assert_eq!(before_block[0], block[0]);
        assert_eq!(before_block[2], block[2]);
    }

    #[test]
    fn long_caption_stays_on_one_english_line_at_every_size() {
        let source = "आपको याद भी नहीं रहेगा कि मैंने lock किया या नहीं किया। ";
        let translation = "You are not questioning it, and you are not thinking about it again. ";
        for size in [22., 64.] {
            let full = translation.repeat(4);
            let mut ui = Runtime::new(
                Subtitle {
                    caption: Caption {
                        original: Some(source.repeat(4)),
                        main: full.clone(),
                    },
                    size,
                },
                subtitle,
                (980., 360.),
                Env::default(),
            );
            ui.frame(0.);
            let elements = ui.elements();
            assert!(
                elements
                    .iter()
                    .all(|e| e.key.as_deref() != Some("original"))
            );
            let caption = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("caption"))
                .unwrap();
            assert!(!caption.wrap, "caption wrapped at {size} px");
            let displayed = ui
                .element_details("caption")
                .unwrap()
                .displayed_text()
                .unwrap()
                .to_owned();
            assert!(displayed.starts_with('…'), "older text was not elided");
            assert!(
                displayed.trim_end().ends_with("again."),
                "newest text was cut off: {displayed:?}"
            );
            let tail = displayed.trim_start_matches('…').trim_end();
            let start = full.rfind(tail).unwrap();
            assert!(
                start == 0 || full[..start].ends_with(char::is_whitespace),
                "the strip starts inside a word: {displayed:?}"
            );
            let text_size = caption.text_size.unwrap();
            assert!(text_size[0] <= 680., "text overflows at {size} px");
            assert!(text_size[1] <= size * 1.3);
            let block = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("lines"))
                .unwrap()
                .rect;
            assert!(
                block[3] <= size * 1.25 + 30.,
                "caption block is {} px high at {size} px",
                block[3]
            );
        }
    }

    #[test]
    fn single_caption_stays_above_the_bottom_edge() {
        let mut ui = Runtime::new(
            Subtitle {
                caption: Caption {
                    original: Some("こんにちは、世界。".into()),
                    main: "Hello, world.".into(),
                },
                size: 22.,
            },
            subtitle,
            (980., 360.),
            Env::default(),
        );
        ui.frame(0.);
        let (x, y) = ui.find("caption").unwrap();
        assert!((x - 490.).abs() < 2.);
        assert!(y > 300. && y < 360.);
        assert!(ui.find("original").is_none());
    }
}
