//! What a long text lays out in a frame, and that it stays in its place meanwhile.

use super::tests::Harness;
use super::{MEASURED_PER_FRAME, Prepared};
use crate::panes::{Direction, PaneId, Panes};
use egui::{Event, Modifiers, PointerButton, Pos2, ViewportId, pos2, vec2};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

const PANE: PaneId = PaneId::FIRST;

/// Blocks of many kinds and lengths, of narrow letters: they are not as high as their number
/// lets guess.
/// Each has a word of its own, by which it can be found.
fn document(size: usize) -> String {
    let mut text = String::new();
    for n in 0.. {
        if text.len() >= size {
            break;
        }
        let words = "little filling ".repeat(n * 7 % 23);
        text.push_str(&match n % 5 {
            0 => format!("# Head{n}.\n\n"),
            1 => format!("Block{n}. {words}\n\n"),
            2 => format!("- Item{n}. {words}\n- **more** `code`\n\n"),
            3 => format!("```rust\nfn code{n}() {{}}\n\n// {words}\n```\n\n"),
            _ => format!("> Quote{n}. {words}\n\n"),
        });
    }
    text
}

fn unopened(size: usize) -> Harness {
    Harness::unopened(&document(size), Path::new("missing"))
}

/// The length of the texts that were laid out, and the number of those that were not.
fn measured(prepared: &Prepared, pane: PaneId) -> (usize, usize) {
    let known = |known: bool| {
        let blocks = prepared.blocks.iter();
        blocks.filter(move |block| block.height(pane).is_some() == known)
    };
    let length = known(true).map(|block| block.source.len()).sum();
    (length, known(false).count())
}

fn unknown(harness: &Harness) -> usize {
    measured(&harness.prepared, PANE).1
}

fn wants_a_frame(harness: &Harness) -> bool {
    harness.output.viewport_output[&ViewportId::ROOT].repaint_delay == Duration::ZERO
}

/// The top of each text in view that is the only one of its kind.
fn tops(harness: &Harness) -> HashMap<String, f32> {
    let mut found: HashMap<String, Vec<f32>> = HashMap::new();
    for (text, place) in harness.places() {
        if place.bottom() > 0.0 && place.top() < 400.0 && text.contains(|c: char| c.is_numeric()) {
            found.entry(text).or_default().push(place.top());
        }
    }
    found
        .into_iter()
        .filter(|(_, tops)| tops.len() == 1)
        .map(|(text, tops)| (text, tops[0]))
        .collect()
}

/// How far the texts that are in both views moved, which has to be the same for all of them.
fn moved(before: &HashMap<String, f32>, after: &HashMap<String, f32>) -> f32 {
    let distances: Vec<f32> = before
        .iter()
        .filter_map(|(text, top)| Some(after.get(text)? - top))
        .collect();
    assert!(!distances.is_empty(), "{before:?} and {after:?}");
    for distance in &distances {
        assert!((distance - distances[0]).abs() < 1.1, "{distances:?}");
    }
    distances[0]
}

fn assert_in_place(before: &HashMap<String, f32>, after: &HashMap<String, f32>, what: &str) {
    assert!(
        moved(before, after).abs() < 1.1,
        "{what}: {before:?} and {after:?}"
    );
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Takes the scroll bar to this height of the pane and lets go of it.
fn drag_bar(harness: &mut Harness, y: f32) {
    let handle = pos2(395.0, 5.0);
    harness.frame(vec![Event::PointerMoved(handle)]);
    harness.frame(vec![button(handle, true)]);
    let to = pos2(395.0, y);
    harness.frame(vec![Event::PointerMoved(to)]);
    harness.frame(vec![button(to, false)]);
    harness.frame(vec![Event::PointerMoved(pos2(50.0, 50.0))]);
}

fn wheel(points: f32) -> Event {
    Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, points),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn the_first_frame_measures_only_a_part_out_of_view() {
    let mut harness = unopened(500 * 1024);
    harness.frame(vec![]);
    let (length, unknown) = measured(&harness.prepared, PANE);
    let in_view = 4 * 1024;
    assert!(length <= MEASURED_PER_FRAME + in_view, "{length}");
    assert!(unknown > 1000, "{unknown}");
    assert!(harness.shows("Head0.") && harness.shows("Block1."));
}

#[test]
fn all_blocks_are_measured_and_then_no_frame_is_asked_for() {
    let size = 100 * 1024;
    let mut harness = unopened(size);
    let mut frames = 0;
    while frames == 0 || unknown(&harness) > 0 {
        let before = measured(&harness.prepared, PANE).0;
        harness.frame(vec![]);
        frames += 1;
        let after = measured(&harness.prepared, PANE).0;
        assert!(after - before <= MEASURED_PER_FRAME + 4 * 1024, "{after}");
        assert!(wants_a_frame(&harness) || unknown(&harness) == 0);
        assert!(frames <= size / MEASURED_PER_FRAME + 3, "{frames}");
    }
    // The scroll bar fades in and the heights of the last frame are shown.
    for _ in 0..60 {
        harness.frame(vec![]);
    }
    for _ in 0..5 {
        harness.frame(vec![]);
        assert!(!wants_a_frame(&harness));
    }
}

#[test]
fn the_end_can_be_reached_at_once() {
    let mut harness = Harness::unopened(
        &format!("{}The very end.\n", document(300 * 1024)),
        Path::new("missing"),
    );
    harness.frame(vec![]);
    drag_bar(&mut harness, 399.0);
    assert!(unknown(&harness) > 300, "{}", unknown(&harness));
    let end = |harness: &Harness| {
        let places = harness.places();
        let place = places.iter().find(|(text, _)| text == "The very end.");
        place.unwrap_or_else(|| panic!("{places:?}")).1
    };
    let place = end(&harness);
    assert!((place.bottom() - 400.0).abs() < 1.1, "{place:?}");
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
        assert!((end(&harness).top() - place.top()).abs() < 1.1);
    }
}

#[test]
fn what_is_in_view_stays_while_blocks_above_are_measured() {
    let mut harness = unopened(400 * 1024);
    harness.frame(vec![]);
    drag_bar(&mut harness, 200.0);
    let before = tops(&harness);
    assert!(!harness.shows("Head0."));
    let height = |harness: &mut Harness| {
        let blocks = harness.prepared.blocks.len();
        harness.prepared.top_of(blocks * 2 / 5, (PANE, 400.0))
    };
    let guessed = height(&mut harness);
    let mut frames = 0;
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
        assert_in_place(&before, &tops(&harness), &format!("frame {frames}"));
        frames += 1;
    }
    assert!(frames > 5, "{frames}");
    let real = height(&mut harness);
    assert!((real - guessed).abs() > 100.0, "{guessed} was a good guess");
}

#[test]
fn the_wheel_scrolls_by_its_distance_past_blocks_that_come_into_view() {
    for (turn, times) in [(120.0, 25), (-120.0, 25), (35.0, 80)] {
        let mut harness = unopened(400 * 1024);
        harness.frame(vec![]);
        drag_bar(&mut harness, 200.0);
        let mut before = tops(&harness);
        let mut distance = 0.0;
        for step in 0..times + 30 {
            // Only the blocks above are of interest, which are measured last.
            let events = if step < times {
                vec![wheel(turn)]
            } else {
                vec![]
            };
            harness.frame(events);
            let after = tops(&harness);
            distance += moved(&before, &after);
            before = after;
        }
        let expected = turn * times as f32;
        assert!(
            (distance - expected).abs() < 3.0,
            "{distance}, not {expected}"
        );
    }
}

#[test]
fn the_top_block_stays_when_the_width_changes() {
    let mut harness = unopened(150 * 1024);
    harness.frame(vec![]);
    drag_bar(&mut harness, 200.0);
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
    }
    let top = |harness: &Harness| {
        let texts = tops(harness).into_iter();
        let place = texts.min_by(|a, b| a.1.total_cmp(&b.1));
        place.expect("a text in view")
    };
    for width in [300.0, 220.0, 390.0] {
        let (text, before) = top(&harness);
        harness.pane(PANE, width, vec![]);
        assert!(unknown(&harness) > 100, "measured again at {width}");
        let mut frames = 0;
        loop {
            let (now, after) = top(&harness);
            assert_eq!(now, text, "at {width}, frame {frames}");
            assert!((after - before).abs() < 1.1, "{after}, not {before}");
            if unknown(&harness) == 0 {
                break;
            }
            harness.pane(PANE, width, vec![]);
            frames += 1;
        }
        assert!(frames > 3, "{frames}");
    }
}

#[test]
fn the_start_can_be_reached_past_blocks_that_were_not_measured() {
    let mut harness = unopened(400 * 1024);
    harness.frame(vec![]);
    drag_bar(&mut harness, 60.0);
    for _ in 0..40 {
        harness.frame(vec![wheel(2000.0)]);
    }
    let start = tops(&harness)["Head0."];
    assert!((0.0..40.0).contains(&start), "{start}");
}

#[test]
fn the_bar_can_be_dragged_while_blocks_are_measured() {
    let mut harness = unopened(400 * 1024);
    harness.frame(vec![]);
    let handle = pos2(395.0, 5.0);
    harness.frame(vec![Event::PointerMoved(handle)]);
    harness.frame(vec![button(handle, true)]);
    let block = |harness: &Harness| -> usize {
        let number = |text: &str| -> usize {
            let digits = text.chars().skip_while(|c| !c.is_numeric());
            let digits: String = digits.take_while(|c| c.is_numeric()).collect();
            digits.parse().expect("a number in the text")
        };
        tops(harness)
            .keys()
            .map(|text| number(text))
            .min()
            .expect("a text")
    };
    // The text follows the pointer down and up again, however the heights change meanwhile.
    let mut last = 0;
    for y in (20..380).step_by(20) {
        harness.frame(vec![Event::PointerMoved(pos2(395.0, y as f32))]);
        harness.frame(vec![]);
        let now = block(&harness);
        assert!(now > last, "{now} after {last}");
        last = now;
    }
    harness.frame(vec![Event::PointerMoved(handle)]);
    harness.frame(vec![]);
    assert!(harness.shows("Head0."));
    harness.frame(vec![button(handle, false)]);
    let before = tops(&harness);
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
        assert_in_place(&before, &tops(&harness), "after the release");
    }
}

#[test]
fn an_edit_above_the_view_does_not_move_it() {
    let text = document(60 * 1024);
    let mut harness = Harness::new(&text);
    drag_bar(&mut harness, 200.0);
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
    }
    let before = tops(&harness);
    for edited in [
        text.replacen("Block1.", "Block1. with\n\nmore\n\nparagraphs", 1),
        text.replacen("Block1.", &"Longer ".repeat(200), 1),
        text.clone(),
    ] {
        harness.prepared.update(&edited);
        for frame in 0..3 {
            harness.frame(vec![]);
            assert_in_place(&before, &tops(&harness), &format!("frame {frame}"));
        }
    }
}

#[test]
fn a_block_added_before_the_first_one_comes_into_view() {
    let text = document(20 * 1024);
    let mut harness = Harness::new(&text);
    harness.prepared.update(&format!("Brand new.\n\n{text}"));
    harness.frame(vec![]);
    harness.frame(vec![]);
    assert!(harness.shows("Brand new.") && harness.shows("Head0."));
}

#[test]
fn two_panes_measure_the_same_text_each_for_itself() {
    let mut panes = Panes::default();
    panes.split(Direction::Right);
    let other = panes.focused();
    let mut harness = unopened(60 * 1024);
    for _ in 0..10 {
        harness.pane(PANE, 400.0, vec![]);
        harness.pane(other, 250.0, vec![]);
    }
    for pane in [PANE, other] {
        assert_eq!(measured(&harness.prepared, pane).1, 0);
    }
    let blocks = &harness.prepared.blocks;
    let height = |pane| -> f32 { blocks.iter().filter_map(|block| block.height(pane)).sum() };
    assert!(height(other) > height(PANE));
}

#[test]
fn another_font_size_measures_every_block_again() {
    let mut harness = Harness::new(&document(40 * 1024));
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
    }
    let height = |harness: &mut Harness| {
        let blocks = harness.prepared.blocks.len();
        harness.prepared.top_of(blocks, (PANE, 400.0))
    };
    let small = height(&mut harness);
    harness.ctx.all_styles_mut(|style| {
        for font in style.text_styles.values_mut() {
            font.size *= 1.5;
        }
    });
    harness.frame(vec![]);
    assert!(unknown(&harness) > 10);
    while unknown(&harness) > 0 {
        harness.frame(vec![]);
    }
    assert!(height(&mut harness) > 1.3 * small);
}
