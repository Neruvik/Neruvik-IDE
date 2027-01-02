//! What a person waits for in a Markdown file, timed through the app: opening it, typing,
//! changing the width and scrolling.

use super::{Sample, Times, documents, measure, print_head, print_remainder, print_row};
use crate::panes::PaneId;
use crate::preferences::Preferences;
use crate::ui::text_timings;
use crate::{App, RunUiQuiet as _, preview};
use egui::{Context, Event, Galley, Pos2, Rect, Vec2, vec2};
use std::fs;
use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FILE: &str = "sample.md";

/// The room the editor has in a window of 1920 x 1080 with the panels at its sides open.
const SIZE: Vec2 = vec2(1030.0, 700.0);

/// Two widths under the one at which the column of the preview stops growing.
const WIDTHS: [f32; 2] = [800.0, 790.0];

/// The editor's part of the window, without a window.
struct Window {
    ctx: Context,
    app: App,
    size: Vec2,
    time: f64,
    _project: tempfile::TempDir,
}

/// What it took to draw a frame.
struct Drawn {
    ui: Duration,
    tessellate: Duration,
    /// Differs when something is drawn elsewhere.
    places: f64,
}

impl Window {
    fn new(sample: &Sample) -> Self {
        let project = tempfile::tempdir().expect("a folder for the project");
        fs::write(project.path().join(FILE), &sample.text).expect("the sample is written");
        let ctx = super::context();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.preferences = Preferences::default();
        app.language_servers = false;
        app.open_project(project.path(), &ctx);
        let mut window = Self {
            ctx,
            app,
            size: SIZE,
            time: 0.0,
            _project: project,
        };
        window.rest();
        window
    }

    /// A window with the file open.
    fn with_text(sample: &Sample) -> Self {
        let mut window = Self::new(sample);
        window.app.open_tab(Path::new(FILE));
        window.rest();
        window
    }

    /// A window with the file open and rendered.
    fn with_preview(sample: &Sample) -> Self {
        let mut window = Self::with_text(sample);
        window.app.toggle_preview(0, PaneId::FIRST);
        window.measure_all();
        window.rest();
        window
    }

    /// Frames until every block of the preview is laid out.
    fn measure_all(&mut self) -> Duration {
        let mut longest = Duration::ZERO;
        loop {
            let drawn = self.frame(vec![]);
            let prepared = self.app.tabs[0].preview.as_ref();
            if preview::timings::is_measured(prepared.expect("the preview is drawn")) {
                return longest;
            }
            longest = longest.max(drawn.ui + drawn.tessellate);
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Drawn {
        self.time += 1.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        let start = Instant::now();
        let output = self.ctx.run_ui_quiet(input, |ui| {
            app.shortcuts(&ui.ctx().clone());
            app.workbench(ui);
        });
        let ui = start.elapsed();
        let start = Instant::now();
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let tessellate = start.elapsed();
        let places = primitives
            .iter()
            .filter_map(|clipped| match &clipped.primitive {
                egui::epaint::Primitive::Mesh(mesh) => Some(&mesh.vertices),
                egui::epaint::Primitive::Callback(_) | egui::epaint::Primitive::Clear(_) => None,
            })
            .flatten()
            .map(|vertex| f64::from(vertex.pos.y) + f64::from(vertex.uv.x))
            .sum();
        black_box(primitives);
        Drawn {
            ui,
            tessellate,
            places,
        }
    }

    /// Frames without input, after which egui has forgotten the layouts nobody asked for.
    fn rest(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }

    /// The text as it was last laid out.
    fn galley(&self) -> Arc<Galley> {
        let highlight = self.app.tabs[0].view.highlight.as_ref();
        highlight
            .and_then(text_timings::galley)
            .expect("the text is laid out")
    }

    /// The slowest of the frames that one turn of the wheel takes.
    fn scroll(&mut self, pages: f32) -> Drawn {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Page,
            delta: vec2(0.0, -pages),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        };
        let mut slowest = self.frame(vec![wheel]);
        for _ in 0..3 {
            let next = self.frame(vec![]);
            let places = next.places;
            if next.ui + next.tessellate > slowest.ui + slowest.tessellate {
                slowest = next;
            }
            slowest.places = places;
        }
        slowest
    }
}

/// Prints the parts of a frame that is drawn by one `run`.
fn print_frame(document: &str, what: &str, run: impl FnMut() -> Drawn) -> [Times; 2] {
    let mut run = run;
    let times = measure(|| {
        let drawn = run();
        [drawn.ui, drawn.tessellate]
    });
    print_row(document, what, &times[0]);
    print_row(document, &format!("{what}: tessellate"), &times[1]);
    times
}

fn open_text(sample: &Sample) {
    let mut window = Window::new(sample);
    let times = measure(|| {
        if !window.app.tabs.is_empty() {
            window.app.close_tab(0);
        }
        window.rest();
        assert!(window.app.tabs.is_empty(), "the file is closed first");
        let start = Instant::now();
        window.app.open_tab(Path::new(FILE));
        let read = start.elapsed();
        let drawn = window.frame(vec![]);
        assert_eq!(window.galley().text(), sample.text);
        [read, drawn.ui, drawn.tessellate]
    });
    for (what, times) in ["read", "first frame", "tessellate"].iter().zip(&times) {
        print_row(&sample.name, &format!("Open text: {what}"), times);
    }
    let stages = text_timings::stages(&sample.text);
    print_remainder(&sample.name, "Open text: other", &times[1], &stages);
}

fn open_preview(sample: &Sample) {
    let mut window = Window::with_text(sample);
    let times = print_frame(&sample.name, "Open preview: first frame", || {
        window.app.tabs[0].preview = None;
        if window.app.panes.previewing() {
            window.app.toggle_preview(0, PaneId::FIRST);
        }
        window.rest();
        window.app.toggle_preview(0, PaneId::FIRST);
        let drawn = window.frame(vec![]);
        assert!(window.app.tabs[0].preview.is_some(), "the preview is drawn");
        drawn
    });
    let longest = measure(|| {
        window.app.tabs[0].preview = None;
        window.frame(vec![]);
        [window.measure_all()]
    });
    print_row(
        &sample.name,
        "Open preview: longest later frame",
        &longest[0],
    );
    let stages = preview::timings::stages(&sample.text);
    print_remainder(&sample.name, "Open preview: other", &times[0], &stages);
}

fn unchanged(sample: &Sample) {
    let mut window = Window::with_text(sample);
    let galley = window.galley();
    print_frame(&sample.name, "Unchanged text", || window.frame(vec![]));
    assert!(
        Arc::ptr_eq(&galley, &window.galley()),
        "an unchanged text is laid out again"
    );
    let mut window = Window::with_preview(sample);
    print_frame(&sample.name, "Unchanged preview", || window.frame(vec![]));
}

/// The frames that a character takes, in the middle of the text. Returns the window as typing
/// left it.
fn typing(sample: &Sample, what: &str, mut window: Window) -> Window {
    let middle = sample.text.chars().count() / 2;
    window.app.tabs[0].jump_to(middle);
    window.rest();
    let mut typed = 0;
    let key = || vec![Event::Text("x".to_owned())];
    print_frame(&sample.name, &format!("{what}, after a pause"), || {
        window.rest();
        typed += 1;
        window.frame(key())
    });
    print_frame(&sample.name, &format!("{what}, frame after frame"), || {
        typed += 1;
        window.frame(key())
    });
    let text = &window.app.tabs[0].text;
    assert_eq!(text.len(), sample.text.len() + typed, "{what}");
    assert!(text.contains(&"x".repeat(typed)), "{what}");
    window
}

fn type_text(sample: &Sample) {
    typing(sample, "Type", Window::with_text(sample));
    let mut window = Window::with_text(sample);
    window.app.preview_beside(0, PaneId::FIRST);
    window.rest();
    assert!(
        window.app.panes.is_split(),
        "the preview is beside the text"
    );
    let beside = typing(sample, "Type beside preview", window);
    let path = Path::new(FILE);
    let previews = beside
        .app
        .panes
        .all()
        .iter()
        .filter(|pane| pane.previews(path))
        .count();
    assert_eq!(previews, 1, "the preview stays beside the text");
}

fn change_width(sample: &Sample) {
    for (wrap, what) in [(false, "Width of text"), (true, "Width of wrapped text")] {
        let mut window = Window::with_text(sample);
        window.app.preferences.wrap = wrap;
        window.rest();
        let mut widths = WIDTHS.iter().cycle();
        print_frame(&sample.name, what, || {
            let before = window.galley();
            window.size.x = *widths.next().expect("a cycle does not end");
            let drawn = window.frame(vec![]);
            let again = !Arc::ptr_eq(&before, &window.galley());
            assert_eq!(again, wrap, "{what}: laid out again");
            drawn
        });
    }
    let mut window = Window::with_preview(sample);
    let mut widths = WIDTHS.iter().cycle();
    print_frame(&sample.name, "Width of preview", || {
        let before = window.app.pane_rects[0].1.width();
        window.size.x = *widths.next().expect("a cycle does not end");
        let drawn = window.frame(vec![]);
        assert_ne!(
            before.to_bits(),
            window.app.pane_rects[0].1.width().to_bits()
        );
        drawn
    });
}

fn scroll(sample: &Sample) {
    scroll_in(sample, "Scroll text", Window::with_text(sample));
    scroll_in(sample, "Scroll preview", Window::with_preview(sample));
}

fn scroll_in(sample: &Sample, what: &str, mut window: Window) {
    // A jump would show the text in place of the preview.
    let rendered = window.app.panes.previewing();
    window.frame(vec![Event::PointerMoved((SIZE / 2.0).to_pos2())]);
    window.rest();
    let mut places = window.frame(vec![]).places;
    let mut down = false;
    print_frame(&sample.name, what, || {
        // Back and forth, as a short document soon ends.
        down = !down;
        let drawn = window.scroll(if down { 1.0 } else { -1.0 });
        assert_ne!(places.to_bits(), drawn.places.to_bits(), "{what}: moved");
        places = drawn.places;
        drawn
    });
    assert_eq!(window.app.panes.previewing(), rendered, "{what}");
}

#[test]
#[ignore = "measures frames of the app; run it alone in release mode"]
fn scenario_timings() {
    print_head("Scenarios");
    for sample in documents() {
        // One line has a single place to scroll to.
        let lines = sample.text.lines().count() > 1;
        open_text(&sample);
        open_preview(&sample);
        unchanged(&sample);
        type_text(&sample);
        change_width(&sample);
        if lines {
            scroll(&sample);
        }
    }
}
