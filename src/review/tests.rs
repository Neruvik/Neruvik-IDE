use super::*;
use send::Verdict;

const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,4 +1,4 @@\n-old\n+new\n keep\n same\n-last\n+end\ndiff --git a/b.rs b/b.rs\n--- a/b.rs\n+++ b/b.rs\n@@ -1 +1 @@\n-x\n+y\n";

fn pending(path: &str, line: u32) -> Pending {
    Pending {
        spot: Spot {
            path: path.into(),
            line,
            ..Spot::default()
        },
        body: "Why?".into(),
    }
}

/// A review with this diff, laid out, in an app whose project is a new directory.
fn app(pendings: Vec<Pending>) -> std::io::Result<(tempfile::TempDir, Context, App)> {
    let temp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.preferences_path = None;
    app.open_project(temp.path(), &ctx);
    let pull = PullRequest {
        number: 7,
        head_ref_oid: "one".into(),
        ..PullRequest::default()
    };
    let kept = Kept {
        pending: pendings,
        body: "Good.".into(),
        ..Kept::default()
    };
    app.reviews.memory.keep(7, &kept);
    let mut review = Review::new(pull, kept, Layout::Inline);
    review.set_diff(Ok(DIFF.into()));
    for file in &mut review.files {
        file.lay_out(Layout::Inline);
    }
    review.finish = Some(Finish::default());
    app.reviews.review = Some(review);
    Ok((temp, ctx, app))
}

fn review(app: &mut App) -> &mut Review {
    app.reviews.review.as_mut().expect("a review is open")
}

#[test]
fn a_review_that_was_not_sent_keeps_what_did_not_go_out() -> std::io::Result<()> {
    let (_temp, ctx, mut app) = app(vec![pending("src/a.rs", 1), pending("b.rs", 1)])?;
    let one = Arc::new(AtomicUsize::new(1));
    app.reviewed(Kind::Sent(7, one), Err("no network".into()), &ctx);
    let left = review(&mut app);
    assert_eq!(left.kept.pending, [pending("b.rs", 1)]);
    assert_eq!(left.kept.body, "Good.");
    let error = left.finish.as_ref().and_then(|finish| finish.error.clone());
    assert_eq!(error.as_deref(), Some("no network"));
    assert_eq!(app.reviews.memory.of(7).pending.len(), 1);
    app.reviewed(Kind::Sent(7, Arc::default()), Ok(String::new()), &ctx);
    assert!(review(&mut app).finish.is_none());
    assert_eq!(app.reviews.memory.of(7), Kept::default());
    Ok(())
}

#[test]
fn an_unfinished_review_comes_back_with_the_project() -> std::io::Result<()> {
    let (temp, ctx, mut app) = app(vec![pending("b.rs", 1)])?;
    app.persist_session();
    let mut again = App::new(&ctx, None);
    again.recent_path = None;
    again.preferences_path = None;
    again.open_project(temp.path(), &ctx);
    assert_eq!(again.reviews.memory.of(7).pending, [pending("b.rs", 1)]);
    Ok(())
}

#[test]
fn steps_go_over_the_files_but_not_the_folded_ones() -> std::io::Result<()> {
    let (_temp, _ctx, mut app) = app(Vec::new())?;
    let review = review(&mut app);
    let mut seen = Vec::new();
    for by in [1, 1, 1, 1, -1] {
        review.step(by);
        seen.push(review.current);
        review.top = review.current.map_or(0, |(file, _)| file);
    }
    let places = [(0, 0), (0, 4), (1, 0), (1, 0), (0, 4)];
    assert_eq!(seen, places.map(Some));
    let files = std::mem::take(&mut review.files);
    review.view(&files[1], true);
    assert!(review.folded(&files[1]) && !review.folded(&files[0]));
    review.files = files;
    review.step(1);
    assert_eq!(review.current, Some((0, 4)));
    Ok(())
}

#[test]
fn a_file_that_changed_is_to_be_viewed_again() -> std::io::Result<()> {
    let (_temp, _ctx, mut app) = app(Vec::new())?;
    let review = review(&mut app);
    let files = std::mem::take(&mut review.files);
    review.view(&files[0], true);
    review.view(&files[1], true);
    let next = files::files(&DIFF.replace("+end", "+the end"));
    assert!(!review.viewed(&next[0]));
    assert!(review.viewed(&next[1]));
    Ok(())
}

#[test]
fn a_draft_of_the_agent_becomes_a_comment_that_waits() -> std::io::Result<()> {
    let (_temp, _ctx, mut app) = app(Vec::new())?;
    let review = review(&mut app);
    review.assist.drafts = vec![assist::Draft {
        path: "src/a.rs".into(),
        line: 2,
        body: "Test?".into(),
    }];
    review.take_draft(0);
    assert_eq!(review.assist.drafts, []);
    let spot = &review.kept.pending[0].spot;
    // The line did not change, so that both of its numbers are known.
    assert_eq!((spot.line, spot.other), (2, Some(2)));
    assert_eq!(review.lost(), 0);
    review.kept.pending.push(pending("src/a.rs", 90));
    assert_eq!(review.lost(), 1);
    Ok(())
}

#[test]
fn new_commits_do_not_move_the_comments() -> std::io::Result<()> {
    let (_temp, _ctx, mut app) = app(vec![pending("b.rs", 1)])?;
    let review = review(&mut app);
    let pull = |head: &str| PullRequest {
        number: 7,
        title: "Other".into(),
        head_ref_oid: head.into(),
        ..PullRequest::default()
    };
    review.follow(&[pull("two")]);
    assert!(review.newer);
    assert_eq!(review.pull.head_ref_oid, "one");
    review.follow(&[pull("one")]);
    assert!(!review.newer);
    assert_eq!(review.pull.title, "Other");
    let sending = send::to_github(&review.pull, &review.kept, Verdict::Comment);
    let input = sending.requests[0].input.as_deref().unwrap_or_default();
    assert!(input.contains("\"commit_id\":\"one\""), "{input}");
    Ok(())
}

#[test]
fn review_lines_point_at_their_symbol() {
    let text =
        "<?php\n    return $this->find($id);\nfn \u{105}\u{15b}\u{107}() {}\n    plain line\n";
    assert_eq!(
        symbol_on_line(text, 1),
        Some("<?php\n    return $this->".chars().count())
    );
    let plain = text[..text.find("plain").unwrap()].chars().count();
    assert_eq!(symbol_on_line(text, 3), Some(plain));
    let declared = text[..text.find("\u{105}\u{15b}\u{107}").unwrap()]
        .chars()
        .count();
    assert_eq!(symbol_on_line(text, 2), Some(declared));
    assert_eq!(symbol_on_line(text, 9), None);
    let prompt = review_prompt("PR #2 Fix", "src/a.rs", 4, &["ada: Why?".into()]);
    assert!(prompt.contains("src/a.rs") && prompt.contains("- ada: Why?"));
}
