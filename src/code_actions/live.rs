use super::title;
use crate::{App, Operation, preferences::AutoSave};
use egui::Context;
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

fn until(app: &mut App, ctx: &Context, mut done: impl FnMut(&mut App) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        app.poll(ctx);
        if done(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[test]
#[ignore = "uruchamia rust-analyzer"]
fn rust_analyzer_formats_on_save_and_offers_fixes() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir_all(root.join("src"))?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )?;
    let main = root.join("src/main.rs");
    fs::write(&main, "fn main(){let value=1;println!(\"{value}\");}\n")?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.open_project(root, &ctx);
    app.open_tab(Path::new("src/main.rs"));
    app.request(Operation::Hover, &ctx, true);
    assert!(
        until(&mut app, &ctx, |app| {
            app.active
                .is_some_and(|index| app.ready_server(index).is_some())
        }),
        "{}",
        app.status
    );

    // A save waits for the formatter, then writes the formatted text.
    app.tabs[0].text.push('\n');
    app.tabs[0].changes += 1;
    app.save(&ctx);
    assert!(app.tabs[0].pending_save.is_some());
    assert!(until(&mut app, &ctx, |app| app.tabs[0]
        .pending_save
        .is_none()));
    assert_eq!(
        fs::read_to_string(&main)?,
        "fn main() {\n    let value = 1;\n    println!(\"{value}\");\n}\n",
        "{}",
        app.status
    );

    app.preferences.auto_save = AutoSave::AfterDelay;
    app.tabs[0].text = "fn main(){ let value=2; println!(\"{value}\"); }\n".into();
    app.tabs[0].changes += 1;
    app.save_automatically(0, &ctx);
    assert!(app.tabs[0].pending_save.is_some());
    assert!(until(&mut app, &ctx, |app| {
        app.tabs[0].pending_save.is_none() && !app.tabs[0].saving()
    }));
    assert_eq!(
        fs::read_to_string(&main)?,
        "fn main() {\n    let value = 2;\n    println!(\"{value}\");\n}\n",
        "{}",
        app.status
    );

    // Ctrl+. on the variable offers to write its type out.
    let text = app.tabs[0].text.clone();
    app.tabs[0].view.cursor = text[..text.find("value").unwrap_or(0)].chars().count() + 1;
    let mut asked: Option<Instant> = None;
    let found = until(&mut app, &ctx, |app| {
        let waiting = app
            .requests
            .iter()
            .any(|r| r.operation == Operation::CodeActions);
        if app.code_actions.items.is_empty()
            && !waiting
            && asked.is_none_or(|at| at.elapsed() > Duration::from_secs(2))
        {
            // The server may still be loading the project: ask again.
            app.request(Operation::CodeActions, &ctx, true);
            asked = Some(Instant::now());
        }
        app.code_actions
            .items
            .iter()
            .any(|action| title(action).0.contains("explicit type"))
    });
    let titles: Vec<String> = app
        .code_actions
        .items
        .iter()
        .map(|action| title(action).0.to_owned())
        .collect();
    assert!(found, "{titles:?} {}", app.status);
    let index = titles
        .iter()
        .position(|t| t.contains("explicit type"))
        .unwrap_or(0);
    app.run_code_action(index);
    assert!(
        app.tabs[0].text.contains("let value: i32 = 2;"),
        "{}",
        app.tabs[0].text
    );
    Ok(())
}
