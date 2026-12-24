use super::*;
use crate::watch::Outside;
use crate::{App, RunUiQuiet as _};
use egui::{Event, Key, Modifiers, Rect, pos2, vec2};
use std::time::{Duration, Instant};

const FILE: &str = "big.log";

fn at(line: usize, character: usize) -> Position {
    Position { line, character }
}

fn index(text: &str) -> Text {
    Text::new(text.into(), Encoding::default())
}

#[test]
fn a_long_line_is_split_into_rows_at_characters() {
    let long = "é".repeat(MAX_ROW);
    let text = index(&format!("a\r\n{long}\n"));
    let lines: Vec<u32> = text.rows.iter().map(|row| row.line).collect();
    assert_eq!(lines, [0, 1, 1, 2]);
    assert_eq!(text.line_count(), 3);
    assert_eq!(&text.content[text.range(0)], "a");
    let pieces = [text.range(1), text.range(2)].map(|range| &text.content[range]);
    assert_eq!(pieces.concat(), long);
    assert_eq!(text.range(3), text.content.len()..text.content.len());
    assert_eq!(index("").rows, [Row { start: 0, line: 0 }]);
}

#[test]
fn places_are_counted_as_the_editor_counts_them() {
    let text = index("ab\r\n🦀é\r\nend");
    let crab = 4;
    assert_eq!(text.position(crab + 4), at(1, 2));
    assert_eq!(text.offset(1, 2, char::len_utf16), crab + 4);
    assert_eq!(text.offset(1, 1, |_| 1), crab + 4);
    assert_eq!(text.offset(0, 99, |_| 1), 2, "stops before the line ending");
    assert_eq!(text.offset(99, 1, |_| 1), text.content.len() - 2);
    // "b", the line ending and the crab.
    assert_eq!(text.after(1, 3), crab + 4);
    for row in 0..text.rows.len() {
        let start = text.start(row);
        assert_eq!(text.row_of(start), row);
        assert_eq!(text.position(start), at(row, 0));
    }
}

#[test]
fn find_goes_on_from_the_last_match_and_starts_again() {
    let mut file = LargeFile::new();
    assert!(!file.find_next("x"), "nothing was read yet");
    file.show(index("x1\nx2\n"), (6, None));
    let mut found = Vec::new();
    for _ in 0..3 {
        assert!(file.find_next("x"));
        found.push(file.selection.range());
    }
    assert_eq!(found, [0..1, 3..4, 0..1]);
    assert_eq!(file.position(), at(0, 1));
    assert!(!file.find_next("y"));
}

#[test]
fn a_jump_waits_for_the_text() {
    let mut file = LargeFile::new();
    file.select(at(1, 1), 2);
    file.show(index("one\r\ntwo\r\n"), (10, None));
    assert_eq!(file.selected_text().as_deref(), Some("wo"));
    file.select(at(0, 2), 3);
    assert_eq!(file.selected_text().as_deref(), Some("e\nt"));
    // The caret stays in a text that got shorter.
    file.show(index("é"), (2, None));
    assert_eq!(file.selected_text(), None);
    assert_eq!(file.caret(), 2);
}

struct Harness {
    ctx: Context,
    app: App,
    project: tempfile::TempDir,
}

impl Harness {
    fn new(content: &[u8]) -> io::Result<Self> {
        let project = tempfile::tempdir()?;
        fs::write(project.path().join(FILE), content)?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.preferences_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(Path::new(FILE));
        Ok(Self { ctx, app, project })
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
            events,
            ..egui::RawInput::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run_ui_quiet(input, |ui| app.draw(ui));
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
    }

    fn large(&self) -> Option<&LargeFile> {
        self.app.tabs[0].large.as_ref()
    }

    /// Draws until the file was read.
    fn load(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.frame(vec![]);
            let ready = self
                .large()
                .is_none_or(|large| large.loading.is_none() && !large.outdated);
            if ready {
                return;
            }
            assert!(Instant::now() < deadline, "the file was not read");
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn log(lines: usize) -> String {
    (1..=lines).map(|n| format!("entry number {n}\n")).collect()
}

#[test]
fn a_large_file_is_shown_and_never_written() -> io::Result<()> {
    let content = log(40_000);
    let mut harness = Harness::new(content.as_bytes())?;
    assert_eq!(harness.app.status, "");
    harness.load();
    assert_eq!(harness.app.tabs[0].line_count(), 40_001);

    harness.key(Key::End, Modifiers::COMMAND);
    assert_eq!(harness.app.tabs[0].cursor_position(), at(40_000, 0));
    harness.key(Key::ArrowUp, Modifiers::SHIFT);
    let selected = harness.app.selected_text(&harness.ctx);
    assert_eq!(selected.as_deref(), Some("entry number 40000\n"));
    let scrolled = harness.large().expect("a large file").scrolls.values();
    assert!(scrolled.into_iter().any(|scroll| scroll.top > 39_900.0));

    harness.frame(vec![Event::Text("x".into())]);
    assert!(harness.app.status.contains("reading only"));
    harness.app.status.clear();
    harness.app.save(&harness.ctx.clone());
    assert!(harness.app.status.contains("reading only"));
    assert!(!harness.app.tabs[0].dirty());
    assert_eq!(
        fs::read(harness.project.path().join(FILE))?,
        content.as_bytes()
    );

    harness.app.find.text = "number 123".into();
    harness.app.find_next();
    assert_eq!(harness.app.tabs[0].cursor_position().line, 122);
    harness.app.open_at_selection(Path::new(FILE), at(6, 6), 6);
    let selected = harness.app.selected_text(&harness.ctx);
    assert_eq!(selected.as_deref(), Some("number"));
    harness.app.go_back(true);
    assert_eq!(harness.app.tabs[0].cursor_position().line, 122);
    Ok(())
}

#[test]
fn a_file_changes_between_being_edited_and_being_shown_with_its_size() -> io::Result<()> {
    let mut harness = Harness::new(b"small\n")?;
    let file = harness.project.path().join(FILE);
    let ctx = harness.ctx.clone();
    fs::write(&file, log(40_000))?;
    harness.app.check_tab(0, &ctx);
    harness.load();
    assert_eq!(harness.app.tabs[0].line_count(), 40_001);

    fs::write(&file, log(50_000))?;
    harness.app.check_tab(0, &ctx);
    harness.load();
    assert_eq!(harness.app.tabs[0].line_count(), 50_001);

    fs::remove_file(&file)?;
    harness.app.check_tab(0, &ctx);
    let outside = harness.app.tabs[0].outside.as_ref();
    assert!(matches!(outside, Some(Outside::Unreadable(_))));

    fs::write(&file, "small again\n")?;
    harness.app.check_tab(0, &ctx);
    let tab = &harness.app.tabs[0];
    assert!(tab.editable() && tab.outside.is_none());
    assert_eq!(tab.text, "small again\n");
    Ok(())
}

#[test]
fn what_was_written_here_stays_to_be_edited() -> io::Result<()> {
    let mut harness = Harness::new(b"small\n")?;
    harness.app.tabs[0].text = log(40_000);
    harness.app.tabs[0].changes += 1;
    let ctx = harness.ctx.clone();
    harness.app.save(&ctx);
    harness.app.check_tab(0, &ctx);
    let tab = &harness.app.tabs[0];
    assert!(tab.editable() && !tab.dirty() && tab.outside.is_none());
    Ok(())
}

#[test]
fn large_files_are_read_in_their_encoding_or_refused() -> io::Result<()> {
    let mut windows = b"caf\xe9 \x80\r\n".repeat(80_000);
    let mut harness = Harness::new(&windows)?;
    harness.load();
    let large = harness.large().expect("a large file");
    assert!(
        large
            .text()
            .is_some_and(|text| text.starts_with("café €\r\n"))
    );
    let encoding = large.encoding().map(|encoding| encoding.to_string());
    assert_eq!(encoding.as_deref(), Some("Windows-1250"));

    windows[0] = 0;
    let harness = Harness::new(&windows)?;
    assert!(harness.app.tabs.is_empty());
    let problem = harness.app.open_problem.map(|problem| problem.kind);
    assert_eq!(problem, Some(Kind::Binary));
    Ok(())
}

#[test]
fn a_file_without_a_project_is_shown_too() -> io::Result<()> {
    let project = tempfile::tempdir()?;
    let file = project.path().join(FILE);
    let content = log(40_000);
    fs::write(&file, &content)?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_single(&file);
    let mut harness = Harness { ctx, app, project };
    let save = Event::Key {
        key: Key::S,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    harness.frame(vec![]);
    harness.frame(vec![save]);
    assert!(harness.app.status.contains("reading only"));
    assert_eq!(fs::read_to_string(&file)?, content);
    Ok(())
}

/// How long a 50 MiB file takes to open and to draw. Run it with `--release` for numbers that
/// mean something: `cargo test --release large_file -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn time_to_open_50_mib() -> io::Result<()> {
    let line = "2026-12-24T12:00:00Z INFO request finished in 12 ms, status 200\n";
    let content = line.repeat(50 * 1024 * 1024 / line.len());
    let started = Instant::now();
    let mut harness = Harness::new(content.as_bytes())?;
    println!("project and tab: {:?}", started.elapsed());
    let started = Instant::now();
    harness.load();
    println!("read in the background: {:?}", started.elapsed());
    harness.key(Key::End, Modifiers::COMMAND);
    let started = Instant::now();
    for _ in 0..100 {
        harness.key(Key::PageUp, Modifiers::NONE);
    }
    println!("a frame while scrolling: {:?}", started.elapsed() / 100);
    let started = Instant::now();
    harness.app.find.text = "nowhere".into();
    harness.app.find_next();
    println!("find without a match: {:?}", started.elapsed());
    Ok(())
}
