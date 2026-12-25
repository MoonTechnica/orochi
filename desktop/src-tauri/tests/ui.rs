//! The window's rendering, driven from `cargo test` so it is covered by the same command as
//! everything else. The scenarios live in `desktop/tests/ui.test.mjs`, which runs the real
//! `src/app.js` against view output recorded from a real run.
use std::process::Command;

#[test]
fn the_window_draws_what_the_views_return() {
    let desktop = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("desktop directory");
    let status = Command::new("node")
        .args(["--test", "tests/ui.test.mjs"])
        .current_dir(desktop)
        .status()
        .expect("node is needed to test the window, as python3 is to test the terminal");
    assert!(status.success());
}

/// A plain command runs on the thread that draws, and most wait for the one store: the window
/// stood still for as long as a deletion or another read took.
#[test]
fn only_what_must_runs_on_the_drawing_thread() {
    let main = include_str!("../src/main.rs");
    let plain: Vec<&str> = main
        .split("#[tauri::command]\n")
        .skip(1)
        .filter_map(|after| {
            let line = after.lines().find(|line| !line.starts_with("#["))?;
            line.strip_prefix("fn ")?.split('(').next()
        })
        .collect();
    // What is typed into a terminal keeps its order there; the rest only hands on to the system.
    assert_eq!(
        plain,
        [
            "notify",
            "badge",
            "term_open",
            "term_write",
            "term_resize",
            "term_close"
        ]
    );
}
