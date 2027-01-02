//! Interactive shell in a pseudo-terminal, with a vt100 screen drawn by egui.
use super::{
    App, BTreeMap, Color32, Context, FontId, Key, LayoutJob, Path, Stroke, TextFormat, Ui, chrome,
    io, pal, workspace,
};
use crate::button::ActionButton;
use crate::message::Message;
use crate::theme::text;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const SCROLLBACK: usize = 5000;
const FONT: f32 = text::SMALL;
/// Output bursts are coalesced into at most one repaint per this delay.
const REPAINT_DELAY: std::time::Duration = std::time::Duration::from_millis(8);

/// The Terminal tab: an interactive shell, or single commands with history.
pub struct Shell {
    pub interactive: bool,
    pub terminal: Option<Terminal>,
    /// Why the shell could not start.
    pub error: Option<String>,
    /// Focus the shell on the next frame.
    pub focus: bool,
    /// A command that the person runs in it from another place.
    pub typed: Option<String>,
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            interactive: true,
            terminal: None,
            error: None,
            focus: false,
            typed: None,
        }
    }
}

pub struct Terminal {
    parser: Arc<Mutex<vt100::Parser>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    /// Taken only when the terminal is dropped.
    child: Option<Box<dyn Child + Send + Sync>>,
    exited: Arc<AtomicBool>,
    size: (u16, u16),
    /// Lines scrolled back from the bottom.
    scroll: usize,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Killing waits up to a moment for SIGHUP before SIGKILL, and the process must
        // be reaped afterwards, so both happen off the UI thread.
        if let Some(mut child) = self.child.take() {
            // The writer's destructor sends a newline and EOF to the shell, which
            // would run a command the user typed but did not submit. It goes to the
            // cleanup thread so it is dropped only after the shell is gone.
            let writer = std::mem::replace(&mut self.writer, Box::new(io::sink()));
            std::thread::spawn(move || {
                let _ = child.kill();
                let _ = child.wait();
                drop(writer);
            });
        }
    }
}

/// Only the local preferences can select the program for new terminals.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ShellChoice {
    #[cfg(unix)]
    Zsh,
    #[cfg(unix)]
    Bash,
    #[cfg(unix)]
    Fish,
    #[cfg(unix)]
    Sh,
    #[cfg(windows)]
    Pwsh,
    #[cfg(windows)]
    Powershell,
    #[cfg(windows)]
    Cmd,
    #[default]
    #[serde(other)]
    System,
}

impl ShellChoice {
    #[cfg(unix)]
    pub(super) const OPTIONS: &[Self] =
        &[Self::System, Self::Zsh, Self::Bash, Self::Fish, Self::Sh];
    #[cfg(windows)]
    pub(super) const OPTIONS: &[Self] = &[Self::System, Self::Pwsh, Self::Powershell, Self::Cmd];

    pub(super) fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::System => t!("prefs.system_shell"),
            #[cfg(unix)]
            Self::Zsh => "zsh".into(),
            #[cfg(unix)]
            Self::Bash => "bash".into(),
            #[cfg(unix)]
            Self::Fish => "fish".into(),
            #[cfg(unix)]
            Self::Sh => "sh".into(),
            #[cfg(windows)]
            Self::Pwsh => "pwsh.exe".into(),
            #[cfg(windows)]
            Self::Powershell => "powershell.exe".into(),
            #[cfg(windows)]
            Self::Cmd => "cmd.exe".into(),
        }
    }

    fn program(self) -> Result<String, String> {
        if self == Self::System {
            return Ok(shell());
        }
        let name = self.label();
        workspace::locate(&name)
            .filter(|path| path.is_absolute())
            .and_then(|path| path.into_os_string().into_string().ok())
            .ok_or_else(|| t!("prefs.shell_missing", shell = name).into_owned())
    }
}

/// The user's shell: `$SHELL` on Unix, PowerShell or `%COMSPEC%` on Windows.
pub fn shell() -> String {
    if cfg!(windows) {
        if workspace::find_tool("pwsh.exe") {
            "pwsh.exe".into()
        } else if workspace::find_tool("powershell.exe") {
            "powershell.exe".into()
        } else {
            std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
        }
    } else {
        std::env::var("SHELL")
            .ok()
            .filter(|shell| Path::new(shell).is_file())
            .unwrap_or_else(|| {
                if Path::new("/bin/bash").is_file() {
                    "/bin/bash".into()
                } else {
                    "/bin/sh".into()
                }
            })
    }
}

impl Terminal {
    pub fn spawn(
        root: &Path,
        program: &str,
        args: &[&str],
        variables: &BTreeMap<String, String>,
        size: (u16, u16),
        ctx: &Context,
    ) -> io::Result<Self> {
        let system = native_pty_system();
        let pair = system
            .openpty(PtySize {
                rows: size.0,
                cols: size.1,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(io::Error::other)?;
        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.cwd(root);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "Neruvik");
        for (name, value) in variables {
            command.env(name, value);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(io::Error::other)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(size.0, size.1, SCROLLBACK)));
        let exited = Arc::new(AtomicBool::new(false));
        let (screen, done, ctx) = (Arc::clone(&parser), Arc::clone(&exited), ctx.clone());
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if let Ok(mut parser) = screen.lock() {
                            parser.process(&buffer[..read]);
                        }
                        ctx.request_repaint_after(REPAINT_DELAY);
                    }
                }
            }
            done.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
        Ok(Self {
            parser,
            writer,
            master: pair.master,
            child: Some(child),
            exited,
            size,
            scroll: 0,
        })
    }

    pub fn alive(&mut self) -> bool {
        !self.exited.load(Ordering::Relaxed)
            && self
                .child
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.scroll = 0;
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        let size = (rows.max(2), cols.max(10));
        if size == self.size {
            return;
        }
        self.size = size;
        let _ = self.master.resize(PtySize {
            rows: size.0,
            cols: size.1,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut parser) = self.parser.lock() {
            parser.screen_mut().set_size(size.0, size.1);
        }
    }

    /// The visible text, for tests and copying.
    pub fn contents(&self) -> String {
        self.parser
            .lock()
            .map_or_default(|parser| parser.screen().contents())
    }

    fn application_cursor(&self) -> bool {
        self.parser
            .lock()
            .is_ok_and(|parser| parser.screen().application_cursor())
    }

    fn bracketed_paste(&self) -> bool {
        self.parser
            .lock()
            .is_ok_and(|parser| parser.screen().bracketed_paste())
    }
}

/// Bytes a terminal expects for a key, or `None` when the key produces text instead.
pub fn key_bytes(
    key: Key,
    modifiers: egui::Modifiers,
    application_cursor: bool,
) -> Option<Vec<u8>> {
    let arrow = |letter: u8| {
        if modifiers.ctrl || modifiers.alt || modifiers.shift {
            let code = 1
                + u8::from(modifiers.shift)
                + 2 * u8::from(modifiers.alt)
                + 4 * u8::from(modifiers.ctrl);
            format!("\x1b[1;{code}{}", letter as char).into_bytes()
        } else if application_cursor {
            vec![0x1b, b'O', letter]
        } else {
            vec![0x1b, b'[', letter]
        }
    };
    if modifiers.ctrl && !modifiers.alt {
        let name = key.name();
        if name.len() == 1 {
            let c = name.as_bytes()[0].to_ascii_lowercase();
            if c.is_ascii_lowercase() {
                return Some(vec![c - b'a' + 1]);
            }
        }
        match key {
            Key::OpenBracket => return Some(vec![0x1b]),
            Key::Backslash => return Some(vec![0x1c]),
            Key::CloseBracket => return Some(vec![0x1d]),
            Key::Space => return Some(vec![0]),
            _ => {}
        }
    }
    let bytes = match key {
        Key::Enter => b"\r".to_vec(),
        Key::Tab if modifiers.shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Backspace if modifiers.alt => b"\x1b\x7f".to_vec(),
        Key::Backspace => b"\x7f".to_vec(),
        Key::Escape => b"\x1b".to_vec(),
        Key::ArrowUp => arrow(b'A'),
        Key::ArrowDown => arrow(b'B'),
        Key::ArrowRight => arrow(b'C'),
        Key::ArrowLeft => arrow(b'D'),
        Key::Home => arrow(b'H'),
        Key::End => arrow(b'F'),
        Key::Insert => b"\x1b[2~".to_vec(),
        Key::Delete => b"\x1b[3~".to_vec(),
        Key::PageUp => b"\x1b[5~".to_vec(),
        Key::PageDown => b"\x1b[6~".to_vec(),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => b"\x1b[15~".to_vec(),
        Key::F6 => b"\x1b[17~".to_vec(),
        Key::F7 => b"\x1b[18~".to_vec(),
        Key::F8 => b"\x1b[19~".to_vec(),
        Key::F9 => b"\x1b[20~".to_vec(),
        Key::F10 => b"\x1b[21~".to_vec(),
        Key::F11 => b"\x1b[23~".to_vec(),
        Key::F12 => b"\x1b[24~".to_vec(),
        _ => return None,
    };
    Some(bytes)
}

const ANSI: [(u8, u8, u8); 16] = [
    (0x1d, 0x1f, 0x21),
    (0xe0, 0x6c, 0x75),
    (0x98, 0xc3, 0x79),
    (0xe5, 0xc0, 0x7b),
    (0x61, 0xaf, 0xef),
    (0xc6, 0x78, 0xdd),
    (0x56, 0xb6, 0xc2),
    (0xc8, 0xcc, 0xd4),
    (0x5c, 0x63, 0x70),
    (0xff, 0x7b, 0x86),
    (0xb5, 0xe8, 0x90),
    (0xff, 0xd6, 0x8a),
    (0x82, 0xc4, 0xff),
    (0xde, 0x9b, 0xf5),
    (0x7f, 0xd8, 0xe4),
    (0xff, 0xff, 0xff),
];

pub fn color(value: vt100::Color, default: Color32) -> Color32 {
    match value {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(index) if index < 16 => {
            let (r, g, b) = ANSI[index as usize];
            Color32::from_rgb(r, g, b)
        }
        vt100::Color::Idx(index) if index < 232 => {
            let n = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        vt100::Color::Idx(index) => {
            let gray = 8 + (index - 232) * 10;
            Color32::from_gray(gray)
        }
    }
}

impl App {
    fn start_shell(&mut self, size: (u16, u16), ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let shell = match self.preferences.terminal_shell.program() {
            Ok(shell) => shell,
            Err(error) => {
                self.shell.error = Some(error);
                return;
            }
        };
        let mut variables = workspace.settings.variables(&self.environment);
        if cfg!(unix) {
            // portable-pty otherwise inherits the launching shell, even when running zsh.
            variables.insert("SHELL".into(), shell.clone());
        }
        let args: &[&str] = if cfg!(windows) {
            &[]
        } else if Path::new(&shell)
            .file_name()
            .is_some_and(|name| name == "zsh")
        {
            &["-il"]
        } else {
            &["-l"]
        };
        match Terminal::spawn(workspace.root(), &shell, args, &variables, size, ctx) {
            Ok(terminal) => {
                self.shell.terminal = Some(terminal);
                self.shell.error = None;
            }
            Err(error) => self.shell.error = Some(format!("{shell}: {error}")),
        }
    }

    pub(super) fn shell_view(&mut self, ui: &mut Ui, ctx: &Context) {
        let font = FontId::monospace(FONT);
        let (char_width, row_height) =
            ui.fonts_mut(|fonts| (fonts.glyph_width(&font, 'M'), fonts.row_height(&font)));
        let area = ui.available_rect_before_wrap();
        let fit = |space: f32, cell: f32, least: usize| {
            u16::try_from(chrome::whole(space / cell).max(least)).unwrap_or(u16::MAX)
        };
        let rows = fit(area.height() - 4.0, row_height, 2);
        let cols = fit(area.width() - 8.0, char_width, 10);
        if self.shell.terminal.is_none() && self.shell.error.is_none() {
            self.start_shell((rows, cols), ctx);
        }
        if let Some(error) = &self.shell.error {
            let retry = ActionButton::secondary(t!("pty.retry"));
            if Message::error(error).action(retry).show(ui) {
                self.shell.error = None;
            }
            return;
        }
        let id = egui::Id::unique("neruvik-shell");
        let response = ui.interact(area, id, egui::Sense::click());
        if response.clicked() || std::mem::take(&mut self.shell.focus) {
            response.request_focus();
        }
        let focused = response.has_focus();
        if focused {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        }
        let Some(terminal) = &mut self.shell.terminal else {
            return;
        };
        let alive = terminal.alive();
        if let Some(command) = self.shell.typed.take().filter(|_| alive) {
            terminal.write(format!("{command}\r").as_bytes());
        }
        if focused {
            let (out, restart) = keyboard_bytes(ui, terminal, alive);
            if restart {
                self.shell.terminal = None;
                self.start_shell((rows, cols), ctx);
                return;
            }
            if !out.is_empty() && alive {
                terminal.write(&out);
            }
        }
        if response.hovered() {
            let line_speed = ui.options(|options| options.input_options.line_scroll_speed);
            let scroll = ui.input(|input| wheel_delta(input, line_speed));
            if scroll != 0.0 {
                let lines = (scroll / row_height).round();
                terminal.scroll = if lines >= 0.0 {
                    (terminal.scroll + chrome::whole(lines)).min(SCROLLBACK)
                } else {
                    terminal.scroll.saturating_sub(chrome::whole(-lines))
                };
            }
        }
        terminal.resize(rows, cols);
        let Ok(mut parser) = terminal.parser.lock() else {
            return;
        };
        parser.screen_mut().set_scrollback(terminal.scroll);
        terminal.scroll = parser.screen().scrollback();
        let grid = Grid {
            origin: area.min + egui::vec2(4.0, 2.0),
            char_width,
            row_height,
            font,
        };
        let painter = ui.painter_at(area);
        let screen = parser.screen();
        let frame = grid.collect(screen);
        let cursor = (terminal.scroll == 0 && !screen.hide_cursor() && alive)
            .then(|| screen.cursor_position());
        drop(parser);
        grid.paint(ui, &painter, frame);
        if let Some(position) = cursor {
            grid.paint_cursor(&painter, position, focused);
        }
        if !alive {
            painter.text(
                area.right_bottom() - egui::vec2(8.0, 6.0),
                egui::Align2::RIGHT_BOTTOM,
                t!("pty.exited"),
                FontId::proportional(text::SMALL),
                pal().muted,
            );
        }
        ui.allocate_rect(area, egui::Sense::hover());
    }
}

/// The bytes this frame's keyboard and clipboard events send to the shell, and whether
/// Enter asked to restart a shell that has exited.
fn keyboard_bytes(ui: &Ui, terminal: &Terminal, alive: bool) -> (Vec<u8>, bool) {
    let application_cursor = terminal.application_cursor();
    let bracketed = terminal.bracketed_paste();
    let events = ui.input(|input| input.events.clone());
    let mut out: Vec<u8> = Vec::new();
    for event in events {
        match event {
            egui::Event::Text(text) => out.extend(text.as_bytes()),
            egui::Event::Paste(text) if bracketed => {
                out.extend(b"\x1b[200~");
                out.extend(text.as_bytes());
                out.extend(b"\x1b[201~");
            }
            egui::Event::Paste(text) => out.extend(text.replace('\n', "\r").as_bytes()),
            // egui turns Ctrl+C and Ctrl+X into clipboard events.
            egui::Event::Copy => out.push(0x03),
            egui::Event::Cut => out.push(0x18),
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if !alive && key == Key::Enter {
                    return (Vec::new(), true);
                }
                if let Some(bytes) = key_bytes(key, modifiers, application_cursor) {
                    out.extend(bytes);
                }
            }
            _ => {}
        }
    }
    (out, false)
}

/// Consecutive cells that share one text format.
struct Run {
    text: String,
    fg: Color32,
    italic: bool,
    underline: bool,
    /// Byte length of the text up to and including the last non-blank cell.
    trim_to: usize,
}

impl Run {
    fn push(&mut self, cell: &vt100::Cell, blank: bool) {
        if blank {
            self.text.push(' ');
        } else {
            self.text.push_str(cell.contents());
            self.trim_to = self.text.len();
        }
    }
}

/// What one repaint draws, copied out of the screen.
#[derive(Default)]
struct Frame {
    fills: Vec<(egui::Rect, Color32)>,
    rows: Vec<(f32, LayoutJob)>,
}

/// Where the terminal's character cells are on screen.
struct Grid {
    origin: egui::Pos2,
    char_width: f32,
    row_height: f32,
    font: FontId,
}

impl Grid {
    fn cell_rect(&self, row: u16, col: u16, width: f32) -> egui::Rect {
        egui::Rect::from_min_size(
            egui::pos2(
                self.origin.x + f32::from(col) * self.char_width,
                self.origin.y + f32::from(row) * self.row_height,
            ),
            egui::vec2(self.char_width * width, self.row_height),
        )
    }

    /// Reads the visible cells into backgrounds and one text job per row.
    ///
    /// Runs under the parser lock, so it only copies; layout happens afterwards.
    fn collect(&self, screen: &vt100::Screen) -> Frame {
        let background = pal().terminal;
        let foreground = pal().ink;
        let (rows, cols) = screen.size();
        let mut frame = Frame::default();
        for row in 0..rows {
            let mut runs: Vec<Run> = Vec::new();
            for col in 0..cols {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let (fg, bg) = cell_colors(cell, foreground, background);
                if bg != background {
                    let width = if cell.is_wide() { 2.0 } else { 1.0 };
                    frame.fills.push((self.cell_rect(row, col, width), bg));
                }
                let (italic, underline) = (cell.italic(), cell.underline());
                let blank = !cell.has_contents();
                match runs.last_mut() {
                    Some(run) if (run.fg, run.italic, run.underline) == (fg, italic, underline) => {
                        run.push(cell, blank);
                    }
                    _ => {
                        let mut run = Run {
                            text: String::new(),
                            fg,
                            italic,
                            underline,
                            trim_to: 0,
                        };
                        run.push(cell, blank);
                        runs.push(run);
                    }
                }
            }
            frame
                .rows
                .push((self.cell_rect(row, 0, 1.0).top(), self.job(runs)));
        }
        frame
    }

    fn job(&self, mut runs: Vec<Run>) -> LayoutJob {
        // Trailing blanks only matter when they carry an underline.
        while let Some(run) = runs.last_mut() {
            if !run.underline {
                run.text.truncate(run.trim_to);
            }
            if run.text.is_empty() {
                runs.pop();
            } else {
                break;
            }
        }
        let mut job = LayoutJob::default();
        for run in runs {
            job.append(
                &run.text,
                0.0,
                TextFormat {
                    font_id: self.font.clone(),
                    color: run.fg,
                    italics: run.italic,
                    underline: if run.underline {
                        Stroke::new(1.0_f32, run.fg)
                    } else {
                        Stroke::NONE
                    },
                    ..TextFormat::default()
                },
            );
        }
        job
    }

    /// Paints a collected frame: backgrounds first, then each row's text.
    fn paint(&self, ui: &Ui, painter: &egui::Painter, frame: Frame) {
        for (rect, bg) in frame.fills {
            painter.rect_filled(rect, 0.0, bg);
        }
        for (top, job) in frame.rows {
            if job.sections.is_empty() {
                continue;
            }
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            painter.galley(egui::pos2(self.origin.x, top), galley, pal().ink);
        }
    }

    /// A filled block when the shell has focus, an outline otherwise.
    fn paint_cursor(&self, painter: &egui::Painter, (row, col): (u16, u16), focused: bool) {
        let rect = self.cell_rect(row, col, 1.0);
        if focused {
            painter.rect_filled(rect, 1.0, pal().accent.gamma_multiply(0.7));
        } else {
            painter.rect_stroke(
                rect,
                1.0,
                Stroke::new(1.0_f32, pal().accent),
                egui::StrokeKind::Inside,
            );
        }
    }
}

/// Text and background colors of a cell: bold brightens the eight basic colors,
/// inverse swaps them and dim fades the text.
fn cell_colors(cell: &vt100::Cell, foreground: Color32, background: Color32) -> (Color32, Color32) {
    let mut fg = color(cell.fgcolor(), foreground);
    let mut bg = color(cell.bgcolor(), background);
    if cell.bold()
        && let vt100::Color::Idx(index) = cell.fgcolor()
        && index < 8
    {
        fg = color(vt100::Color::Idx(index + 8), foreground);
    }
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
    }
    if cell.dim() {
        fg = fg.gamma_multiply(0.6);
    }
    (fg, bg)
}

/// Vertical scroll of this frame's wheel events, unsmoothed, in points.
fn wheel_delta(input: &egui::InputState, line_speed: f32) -> f32 {
    input
        .raw
        .events
        .iter()
        .map(|event| match event {
            egui::Event::MouseWheel { unit, delta, .. } => match unit {
                egui::MouseWheelUnit::Point => delta.y,
                egui::MouseWheelUnit::Line => line_speed * delta.y,
                egui::MouseWheelUnit::Page => input.viewport_rect().height() * delta.y,
            },
            _ => 0.0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::{Duration, Instant};

    #[test]
    fn keys_map_to_terminal_sequences() {
        let none = egui::Modifiers::NONE;
        assert_eq!(key_bytes(Key::Enter, none, false), Some(b"\r".to_vec()));
        assert_eq!(
            key_bytes(Key::ArrowUp, none, false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            key_bytes(Key::ArrowUp, none, true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            key_bytes(Key::ArrowLeft, egui::Modifiers::CTRL, false),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(
            key_bytes(Key::D, egui::Modifiers::CTRL, false),
            Some(vec![4])
        );
        assert_eq!(key_bytes(Key::A, none, false), None);
        assert_eq!(
            key_bytes(Key::Delete, none, false),
            Some(b"\x1b[3~".to_vec())
        );
    }

    #[test]
    fn colors_cover_the_xterm_palette() {
        assert_eq!(color(vt100::Color::Default, Color32::RED), Color32::RED);
        assert_eq!(
            color(vt100::Color::Rgb(1, 2, 3), Color32::RED),
            Color32::from_rgb(1, 2, 3)
        );
        assert_eq!(
            color(vt100::Color::Idx(196), Color32::RED),
            Color32::from_rgb(255, 0, 0)
        );
        assert_eq!(
            color(vt100::Color::Idx(232), Color32::RED),
            Color32::from_gray(8)
        );
    }

    #[test]
    fn old_preferences_keep_the_default_shell() {
        let prefs: crate::preferences::Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.terminal_shell, ShellChoice::System);
        for &choice in ShellChoice::OPTIONS {
            let json = serde_json::to_string(&choice).unwrap();
            assert_eq!(serde_json::from_str::<ShellChoice>(&json).unwrap(), choice);
        }
    }

    #[cfg(unix)]
    #[test]
    fn saved_zsh_choice_starts_an_interactive_login_shell() -> Result<(), Box<dyn std::error::Error>>
    {
        if workspace::locate("zsh").is_none() {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.preferences_path = Some(root.join("preferences.json"));
        app.preferences.terminal_shell = ShellChoice::Zsh;
        app.save_preferences();
        app.preferences = crate::preferences::Preferences::load(app.preferences_path.as_deref());
        let vars = app
            .workspace
            .as_mut()
            .unwrap()
            .settings
            .environments
            .entry(app.environment.clone())
            .or_default();
        vars.insert("ZDOTDIR".into(), root.display().to_string());
        vars.insert("SHELL".into(), "/bin/sh".into());
        std::fs::write(root.join(".zshrc"), "PROMPT='ready> '\n")?;
        app.start_shell((20, 100), &ctx);
        let terminal = app.shell.terminal.as_mut().expect("zsh started");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !terminal.contents().contains("ready>") {
            assert!(Instant::now() < deadline, "{}", terminal.contents());
            std::thread::sleep(Duration::from_millis(20));
        }
        terminal
            .write(b"[[ -o interactive && -o login ]] && print -r -- ran-${SHELL:t}-$((6*7))\r");
        while !terminal.contents().contains("ran-zsh-42") {
            assert!(Instant::now() < deadline, "{}", terminal.contents());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(terminal.alive());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_real_shell_echoes_into_the_screen() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let variables = BTreeMap::from([("NERUVIK_TEST".to_owned(), "zażółć".to_owned())]);
        let mut terminal =
            Terminal::spawn(temp.path(), "/bin/sh", &[], &variables, (10, 60), &ctx).unwrap();
        terminal.write(b"printf '%s|' \"$NERUVIK_TEST\"; pwd\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        let expected = dunce::canonicalize(temp.path()).unwrap();
        loop {
            let text = terminal.contents();
            if text.contains("zażółć|") && text.contains(&*expected.to_string_lossy()) {
                break;
            }
            assert!(Instant::now() < deadline, "screen: {text}");
            std::thread::sleep(Duration::from_millis(20));
        }
        terminal.resize(20, 100);
        assert!(terminal.alive());
        terminal.write(b"exit\r");
        let deadline = Instant::now() + Duration::from_secs(10);
        while terminal.alive() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_terminal_leaves_no_zombie() {
        let temp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        // A shell that ignores SIGHUP is killed with SIGKILL and needs reaping afterwards.
        let terminal = Terminal::spawn(
            temp.path(),
            "/bin/sh",
            &["-c", "trap '' HUP; echo ready; sleep 30"],
            &BTreeMap::new(),
            (10, 60),
            &ctx,
        )
        .unwrap();
        let pid = terminal
            .child
            .as_ref()
            .and_then(|child| child.process_id())
            .unwrap()
            .to_string();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !terminal.contents().contains("ready") {
            assert!(Instant::now() < deadline, "the shell did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(terminal);
        let exists = || {
            std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid])
                .output()
                .is_ok_and(|out| !out.stdout.trim_ascii().is_empty())
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!exists(), "process {pid} is still in the process table");
    }
}
