//! What the ignored `timings` tests share: the documents they measure, how often they run and
//! the tables they print. `CONTRIBUTING.md` says how to run them.

mod scenarios;

use egui::Context;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// Runs of a case that count for its median, after a first one that is told apart.
const RUNS: usize = 10;

const KIB: usize = 1024;

/// The size of the documents that try one shape, just under the largest file that can be edited.
const LARGE: usize = 500 * KIB;

const WORDS: [&str; 24] = [
    "editor", "project", "window", "buffer", "syntax", "render", "memory", "thread", "server",
    "commit", "branch", "request", "table", "column", "index", "query", "layout", "parser",
    "token", "module", "cursor", "scroll", "panel", "schema",
];

/// A Markdown text to measure with.
pub(crate) struct Sample {
    pub(crate) name: String,
    pub(crate) text: String,
}

/// The documents to measure: the file named by `NERUVIK_TIMINGS_FILE`, or else the samples.
pub(crate) fn documents() -> Vec<Sample> {
    let Some(path) = std::env::var_os("NERUVIK_TIMINGS_FILE").map(PathBuf::from) else {
        return samples();
    };
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} is not readable: {error}", path.display()));
    let name = crate::name(&path);
    vec![Sample { name, text }]
}

/// Texts of every size and shape. The same on every machine and in every run.
pub(crate) fn samples() -> Vec<Sample> {
    let sample = |name: &str, text| Sample {
        name: name.to_owned(),
        text,
    };
    vec![
        sample("mixed 16 KiB", mixed(16 * KIB)),
        sample("mixed 64 KiB", mixed(64 * KIB)),
        sample("mixed 200 KiB", mixed(200 * KIB)),
        sample("mixed 500 KiB", mixed(LARGE)),
        sample("one list 500 KiB", one_list(LARGE)),
        sample("footnote 500 KiB", with_footnote(LARGE)),
        sample("one line 500 KiB", one_line(LARGE)),
    ]
}

/// Words picked by a fixed sequence of numbers.
struct Prose(u64);

impl Prose {
    const fn new() -> Self {
        Self(42)
    }

    fn word(&mut self) -> &'static str {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let picked = (self.0 >> 33) % WORDS.len() as u64;
        WORDS[usize::try_from(picked).expect("less than the number of words")]
    }

    fn words(&mut self, count: usize) -> String {
        let words: Vec<_> = (0..count).map(|_| self.word()).collect();
        words.join(" ")
    }

    /// Adds words until the text has `size` bytes, give or take a word.
    fn fill(&mut self, text: &mut String, size: usize) {
        while text.len() < size {
            text.push_str(self.word());
            text.push(' ');
        }
    }
}

/// Headings, paragraphs, lists, tables and code, about a screen of them for each section.
fn mixed(size: usize) -> String {
    let mut prose = Prose::new();
    let mut text = String::from("# Large document\n\n");
    for index in 1.. {
        let section = section(&mut prose, index);
        if text.len() + section.len() > size {
            break;
        }
        text.push_str(&section);
    }
    prose.fill(&mut text, size);
    text.push('\n');
    text
}

fn section(prose: &mut Prose, index: usize) -> String {
    let mut text = format!("## Section {index}: {}\n\n", prose.words(4));
    for _ in 0..2 {
        text.push_str(&format!(
            "{} **{}** and *{}* with `{}_{index}()`. See [{}](https://example.com/{index}). {}.\n\n",
            prose.words(18),
            prose.words(3),
            prose.words(2),
            prose.word(),
            prose.words(2),
            prose.words(22),
        ));
    }
    for _ in 0..4 {
        text.push_str(&format!("- {}\n", prose.words(8)));
    }
    text.push('\n');
    match index % 3 {
        0 => {
            text.push_str("| Name | Value | Notes |\n|---|---:|---|\n");
            for row in 0..6 {
                let (name, notes) = (prose.word(), prose.words(5));
                text.push_str(&format!("| {name} | {} | {notes} |\n", row * index));
            }
            text.push('\n');
        }
        1 => text.push_str(&format!(
            "```rust\nfn section_{index}(input: &str) -> usize {{\n    // {}\n    \
             let total = input.lines().map(str::len).sum();\n    println!(\"{{total}}\");\n    \
             total\n}}\n```\n\n",
            prose.words(6)
        )),
        _ => {}
    }
    text
}

fn one_list(size: usize) -> String {
    let mut prose = Prose::new();
    let mut text = String::new();
    while text.len() < size {
        text.push_str(&format!("- {}\n", prose.words(10)));
    }
    text
}

/// Paragraphs, the first of which refers to a footnote at the end.
fn with_footnote(size: usize) -> String {
    let note = "\n[^note]: The only footnote.\n";
    let mut prose = Prose::new();
    let mut text = String::from("A claim.[^note]\n\n");
    while text.len() + note.len() < size {
        text.push_str(&format!("{}.\n\n", prose.words(40)));
    }
    text.push_str(note);
    text
}

fn one_line(size: usize) -> String {
    let mut text = String::new();
    Prose::new().fill(&mut text, size);
    text.push('\n');
    text
}

/// A context with the fonts and the theme of the app, which decide how long a layout takes.
pub(crate) fn context() -> Context {
    let ctx = Context::default();
    crate::chrome::install_native_fonts(&ctx);
    crate::theme::apply(&ctx, &crate::preferences::Preferences::default().theme);
    ctx
}

/// How long the runs of one thing took.
pub(crate) struct Times {
    /// The first run of all, in which egui draws each glyph for its atlas. A person who starts
    /// the app and opens a file waits this long.
    first: Duration,
    /// The other runs, the fastest first.
    runs: Vec<Duration>,
}

impl Times {
    fn new(first: Duration, mut runs: Vec<Duration>) -> Self {
        assert!(!runs.is_empty(), "a case without a measured run");
        runs.sort_unstable();
        Self { first, runs }
    }

    pub(crate) fn median(&self) -> Duration {
        let runs = &self.runs;
        let middle = runs.len() / 2;
        if runs.len().is_multiple_of(2) {
            (runs[middle - 1] + runs[middle]) / 2
        } else {
            runs[middle]
        }
    }
}

/// Runs a case once and then [`RUNS`] times. Each run returns the times of its parts.
pub(crate) fn measure<const PARTS: usize>(
    mut run: impl FnMut() -> [Duration; PARTS],
) -> [Times; PARTS] {
    let first = run();
    let runs: Vec<_> = (0..RUNS).map(|_| run()).collect();
    std::array::from_fn(|part| {
        let runs = runs.iter().map(|times| times[part]);
        Times::new(first[part], runs.collect())
    })
}

/// Prints what was measured, on what and of which commit, above a table's rows.
pub(crate) fn print_head(title: &str) {
    println!("\n{title}: {}, {} runs\n", machine(), RUNS);
    println!("| Document | What | First, ms | Median, ms | Range, ms |\n|---|---|---:|---:|---:|");
}

pub(crate) fn print_row(document: &str, what: &str, times: &Times) {
    println!("{}", row(document, what, times));
}

/// Prints what the `parts` leave of the median of the `whole`, and which share of it that is.
fn print_remainder(document: &str, what: &str, whole: &Times, parts: &[Times]) {
    let whole = whole.median().as_secs_f64() * 1000.0;
    let parts: Duration = parts.iter().map(Times::median).sum();
    let rest = whole - parts.as_secs_f64() * 1000.0;
    println!(
        "| {document} | {what} | | {rest:.2} | {:.0}% |",
        rest / whole * 100.0
    );
}

fn row(document: &str, what: &str, times: &Times) -> String {
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    let (first, median, runs) = (ms(times.first), ms(times.median()), &times.runs);
    let (min, max) = (ms(runs[0]), ms(runs[runs.len() - 1]));
    format!("| {document} | {what} | {first:.2} | {median:.2} | {min:.2}-{max:.2} |")
}

/// The processor, the system and the commit, as far as they can be found out.
fn machine() -> String {
    let processor = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            let line = info.lines().find(|line| line.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().to_owned())
        })
        .unwrap_or_else(|| std::env::consts::ARCH.to_owned());
    let commit = Command::new("git")
        .args(["describe", "--always", "--dirty"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or_else(
            || "unknown commit".to_owned(),
            |output| String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        );
    format!("{processor}, {}, {commit}", std::env::consts::OS)
}

#[test]
fn samples_are_the_same_every_time_and_as_large_as_they_say() {
    let again = samples();
    for (sample, again) in samples().iter().zip(&again) {
        let name = &sample.name;
        assert!(sample.text == again.text, "{name} differs between calls");
        let kib: usize = name
            .split(' ')
            .find_map(|word| word.parse().ok())
            .expect("a size in the name");
        let (size, target) = (sample.text.len(), kib * KIB);
        assert!(size.abs_diff(target) * 50 <= target, "{name}: {size} bytes");
        assert!((size as u64) < crate::MAX_FILE, "{name}: {size} bytes");
    }
}

#[test]
fn a_row_has_the_median_and_the_range() {
    let times = |ms: &[u64]| {
        let runs = ms.iter().copied().map(Duration::from_millis).collect();
        Times::new(Duration::from_millis(50), runs)
    };
    assert_eq!(
        row("a", "Layout", &times(&[30, 10, 20])),
        "| a | Layout | 50.00 | 20.00 | 10.00-30.00 |"
    );
    assert_eq!(
        row("a", "Layout", &times(&[40, 10, 20, 30])),
        "| a | Layout | 50.00 | 25.00 | 10.00-40.00 |"
    );
}

#[test]
fn the_first_run_is_told_apart() {
    let mut runs = 0;
    let [times] = measure(|| {
        runs += 1;
        [Duration::from_secs(if runs == 1 { 100 } else { 1 })]
    });
    assert_eq!((runs, times.runs.len()), (RUNS + 1, RUNS));
    assert_eq!(times.first, Duration::from_secs(100));
    assert_eq!(times.runs[RUNS - 1], Duration::from_secs(1));
}
