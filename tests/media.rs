//! Pictures, sound and video a conversation produced: what counts as media, where an agent's
//! words may point, how it is kept and when it goes (`docs/conversation-tabs-design.md` §4).
use orochi::{
    acp::{ExecutionEvent, Progress, ToolUpdate},
    activity::{
        Activity, Origin,
        recorder::{Recorder, Seat},
    },
    media::{self, Kind, MediaRef, Source},
    types::*,
};
use std::path::Path;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";

fn candidate() -> ExecutionCandidate {
    ExecutionCandidate {
        id: "claude:opus".into(),
        agent: "claude".into(),
        provider: Provider::ANTHROPIC,
        model: "opus".into(),
        reasoning_level: None,
        mode: None,
        session_strategy: "fresh".into(),
        context_strategy: "none".into(),
        success_probability: 0.8,
        expected_tokens: 1000.0,
        expected_cost: 1.0,
        confidence: 0.5,
        reasons: vec![],
        prediction: None,
        spoken_for: false,
    }
}

#[test]
fn what_is_media_is_read_from_the_bytes_and_html_is_not() {
    let kind = |bytes: &[u8]| media::sniff(bytes).map(|s| (s.mime, s.kind));
    assert_eq!(kind(PNG), Some(("image/png", Kind::Image)));
    assert_eq!(
        kind(b"\xff\xd8\xff\xe0\0\x10JFIF"),
        Some(("image/jpeg", Kind::Image))
    );
    assert_eq!(kind(b"GIF89a\x01\0"), Some(("image/gif", Kind::Image)));
    assert_eq!(
        kind(b"RIFF\0\0\0\0WEBPVP8 "),
        Some(("image/webp", Kind::Image))
    );
    assert_eq!(
        kind(b"RIFF\0\0\0\0WAVEfmt "),
        Some(("audio/wav", Kind::Audio))
    );
    assert_eq!(
        kind(b"\0\0\0\x18ftypmp42\0\0\0\0"),
        Some(("video/mp4", Kind::Video))
    );
    assert_eq!(
        kind(b"\0\0\0\x14ftypqt  \0\0\0\0"),
        Some(("video/quicktime", Kind::Video))
    );
    assert_eq!(
        kind(b"\x1a\x45\xdf\xa3\x01"),
        Some(("video/webm", Kind::Video))
    );
    assert_eq!(kind(b"ID3\x03\0\0\0"), Some(("audio/mpeg", Kind::Audio)));
    assert_eq!(
        kind(b"\0\0\0\x1cftypavif\0\0\0\0"),
        Some(("image/avif", Kind::Image))
    );
    assert_eq!(
        kind(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
        Some(("image/svg+xml", Kind::Image))
    );
    // Whatever the name or the agent's claim, these are not media.
    assert_eq!(
        kind(b"<!doctype html><html><script>alert(1)</script>"),
        None
    );
    assert_eq!(kind(b"%PDF-1.7\n"), None);
    assert_eq!(kind(b"PK\x03\x04"), None);
    assert_eq!(kind(b"just words"), None);
    assert_eq!(kind(b""), None);
}

#[test]
fn an_agent_may_name_files_in_its_tree_and_the_temp_directory_and_nowhere_else() {
    let work = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir(work.path().join("out")).unwrap();
    std::fs::write(work.path().join("out/shot.png"), PNG).unwrap();
    std::fs::write(outside.path().join("secret.png"), PNG).unwrap();
    std::fs::write(temp.path().join("tmp.png"), PNG).unwrap();
    std::fs::write(work.path().join("notes.txt"), b"x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside.path().join("secret.png"),
        work.path().join("link.png"),
    )
    .unwrap();
    let roots = [temp.path().to_path_buf()];
    let text = format!(
        "Saved `out/shot.png`, also ![x]({tmp}), see ({secret}) and link.png and missing.png \
         and notes.txt, plus /etc/hosts.png.",
        tmp = temp.path().join("tmp.png").display(),
        secret = outside.path().join("secret.png").display(),
    );
    let found = media::find_paths(&text, work.path(), &roots);
    let names: Vec<_> = found
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["shot.png", "tmp.png"], "{found:?}");
}

#[test]
fn media_is_kept_once_by_its_hash_privately_and_only_found_by_a_plain_id() {
    let data = tempfile::tempdir().unwrap();
    let reference = |bytes: &[u8]| MediaRef {
        name: "shot.png".into(),
        source: Source::Inline(bytes.to_vec()),
    };
    let first = media::keep(data.path(), "t1", &reference(PNG))
        .unwrap()
        .unwrap();
    let again = media::keep(data.path(), "t1", &reference(PNG))
        .unwrap()
        .unwrap();
    assert_eq!(first.sha, again.sha);
    assert_eq!(first.mime, "image/png");
    let stored = media::file(data.path(), "t1", &first.sha).unwrap();
    assert!(stored.ends_with(format!("activity-media/t1/{}.png", first.sha)));
    assert_eq!(
        std::fs::read_dir(media::thread_dir(data.path(), "t1"))
            .unwrap()
            .count(),
        1
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&stored), 0o600);
        assert_eq!(mode(&media::thread_dir(data.path(), "t1")), 0o700);
    }
    assert!(
        media::file(data.path(), "t2", &first.sha).is_none(),
        "another thread's"
    );
    for (thread, sha) in [
        ("../t1", first.sha.as_str()),
        ("t1", "../../etc/passwd"),
        ("t1", "abcd"),
    ] {
        assert!(
            media::file(data.path(), thread, sha).is_none(),
            "{thread} {sha}"
        );
    }
    // What is not media is not kept, whatever it is called.
    let html = MediaRef {
        name: "evil.png".into(),
        source: Source::Inline(b"<html><script>1</script></html>".to_vec()),
    };
    assert!(media::keep(data.path(), "t1", &html).unwrap().is_none());
}

#[test]
fn base64_blocks_are_decoded_and_a_bare_uri_is_never_fetched() {
    let block = serde_json::json!({"type": "image", "mimeType": "image/png",
        "data": "iVBORw0KGgoAAAANSUhEUgAAAAE=", "uri": "file:///tmp/a/screen.png"});
    let reference = media::from_block(&block, "result").unwrap();
    assert_eq!(reference.name, "screen.png");
    let Source::Inline(bytes) = reference.source else {
        panic!()
    };
    assert!(bytes.starts_with(b"\x89PNG"));
    let only_uri = serde_json::json!({"type": "image", "uri": "https://example.com/x.png"});
    assert!(media::from_block(&only_uri, "result").is_none());
    assert!(media::from_block(&serde_json::json!({"type": "text", "text": "hi"}), "x").is_none());
}

/// `share_file` puts the file in the conversation itself, from the mailbox's process: with an
/// adapter that passes no tool result on (codex-acp), the agent was told "it is in the
/// person's chat now" and nothing was.
#[test]
fn a_shared_file_is_put_in_the_conversation_by_the_mailbox_itself_with_its_caption() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let shot = work.path().join("shot.png");
    std::fs::write(&shot, [PNG, b"shared"].concat()).unwrap();
    std::fs::write(work.path().join("notes.png"), b"not a picture").unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    let (thread, _turn, _seat, attempt) = thread_in(&activity, work.path());
    activity
        .attempt_session(&attempt, "session-1", Some("peer-1"))
        .unwrap();
    let connection = Activity::attach(data.path(), 0).unwrap().into_connection();
    let share = |peer: &str, path: &Path, caption: &str| {
        orochi::activity::share_media(&connection, data.path(), peer, path, caption).unwrap()
    };
    assert!(share("peer-1", &shot, "the home screen"));
    assert!(
        share("peer-1", &shot, "the home screen"),
        "twice is one row"
    );
    assert!(
        !share("nobody", &shot, ""),
        "a peer in no recorded conversation"
    );
    assert!(
        !share("peer-1", &work.path().join("notes.png"), ""),
        "not media by its bytes"
    );
    let rows: Vec<(String, String)> = connection
        .prepare("SELECT text, json_extract(data,'$.caption') FROM items WHERE thread_id=?1 AND kind='media'")
        .unwrap()
        .query_map([&thread], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rows,
        [("shot.png".to_owned(), "the home screen".to_owned())]
    );
    assert_eq!(activity.media(&thread).unwrap().len(), 1);

    // What may be handed over, and a refusal that says which rule it broke.
    assert_eq!(
        media::shareable("shot.png", work.path()).unwrap(),
        std::fs::canonicalize(&shot).unwrap()
    );
    let refused = |asked: &str| {
        media::shareable(asked, work.path())
            .unwrap_err()
            .to_string()
    };
    assert!(refused("missing.png").contains("does not exist"));
    std::fs::write(work.path().join("report.txt"), "x").unwrap();
    assert!(refused("report.txt").contains("not a picture"));
    #[cfg(unix)]
    {
        // `/tmp` is a temporary directory whatever the process's own is.
        let tmp = tempfile::Builder::new()
            .suffix(".png")
            .tempfile_in("/tmp")
            .unwrap();
        std::fs::write(tmp.path(), [PNG, b"tmp"].concat()).unwrap();
        assert!(media::shareable(&tmp.path().to_string_lossy(), work.path()).is_ok());
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap();
        if let Ok(elsewhere) = tempfile::Builder::new().suffix(".png").tempfile_in(&home) {
            std::fs::write(elsewhere.path(), [PNG, b"home"].concat()).unwrap();
            assert!(
                refused(&elsewhere.path().to_string_lossy()).contains("outside the project folder")
            );
        }
    }
}

/// codex-acp passes an MCP tool's result on only as `rawOutput`, so a screenshot Computer Use
/// returned was in no `content` block and never reached the conversation.
#[test]
fn a_picture_only_in_a_tool_calls_raw_output_is_media() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAE=";
    let update = serde_json::json!({
        "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
        "rawOutput": {"result": {"content": [
            {"type": "text", "text": "captured"},
            {"type": "image", "mimeType": "image/png", "data": png}]}}});
    let tool = orochi::acp::tool_update(&update).unwrap();
    assert_eq!(tool.media.len(), 1);
    assert_eq!(tool.output.as_deref(), Some("captured"), "and its words");
    // Carried in both, it is taken once, from `content`.
    let both = serde_json::json!({
        "toolCallId": "c2",
        "content": [{"type": "content", "content": {"type": "image", "mimeType": "image/png", "data": png}}],
        "rawOutput": {"content": [{"type": "image", "mimeType": "image/png", "data": png}]}});
    assert_eq!(orochi::acp::tool_update(&both).unwrap().media.len(), 1);
    let failed = serde_json::json!({"toolCallId": "c3",
        "rawOutput": {"result": {"content": [{"type": "text", "text": "cgWindowNotFound"}]}}});
    assert!(orochi::acp::tool_update(&failed).unwrap().media.is_empty());
}

fn thread_in(activity: &Activity, cwd: &Path) -> (String, String, String, String) {
    activity.project("proj", cwd).unwrap();
    let thread = activity
        .create_thread(
            "proj",
            cwd,
            Some("main"),
            "hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let turn = activity
        .queue_turn(&thread, "take a screenshot", &[], "auto", "terminal")
        .unwrap();
    let seat = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&seat, &candidate(), false, None)
        .unwrap();
    (thread, turn, seat, attempt)
}

#[test]
fn a_screenshot_a_tool_returned_and_a_file_a_reply_named_become_media_rows_and_go_with_the_thread()
{
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("demo.png"), [PNG, b"named"].concat()).unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    let (thread, turn, seat, attempt) = thread_in(&activity, work.path());
    {
        let mut recorder = Recorder::new(
            orochi::activity::share(Activity::open(data.path(), 30).unwrap()),
            Seat {
                thread: thread.clone(),
                turn,
                seat,
                attempt: Some(attempt),
            },
            true,
        );
        recorder.record(&ExecutionEvent::Progress(Progress::Tool(Box::new(
            ToolUpdate {
                id: "call-1".into(),
                title: Some("browser_screenshot".into()),
                status: Some("completed".into()),
                media: vec![MediaRef {
                    name: "page.png".into(),
                    source: Source::Inline([PNG, b"inline"].concat()),
                }],
                ..Default::default()
            },
        ))));
        // The same picture returned again is the same row.
        recorder.record(&ExecutionEvent::Progress(Progress::Tool(Box::new(
            ToolUpdate {
                id: "call-2".into(),
                status: Some("completed".into()),
                media: vec![MediaRef {
                    name: "page.png".into(),
                    source: Source::Inline([PNG, b"inline"].concat()),
                }],
                ..Default::default()
            },
        ))));
        recorder.record(&ExecutionEvent::Text(
            "All done, see demo.png and /etc/passwd.png".into(),
            None,
        ));
        recorder.record(&ExecutionEvent::Finished);
    }
    let reader = Activity::open_read_only(data.path()).unwrap();
    let rows: Vec<(String, String, i64)> = reader
        .prepare("SELECT name, mime, kept FROM v_media WHERE thread_id=?1 ORDER BY seq")
        .unwrap()
        .query_map([&thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("page.png".into(), "image/png".into(), 1),
            ("demo.png".into(), "image/png".into(), 1)
        ],
        "one row for the screenshot returned twice, one for the file the reply named, none for /etc"
    );
    let kept = std::fs::read_dir(media::thread_dir(data.path(), &thread))
        .unwrap()
        .count();
    assert_eq!(kept, 2);
    // The bytes are never in a row, and never in telemetry's file.
    let rows_with_bytes: i64 = reader
        .query_row(
            "SELECT count(*) FROM items WHERE data LIKE '%inline%' AND kind<>'media'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows_with_bytes, 0);

    let listed = activity.media(&thread).unwrap();
    assert_eq!(
        listed.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["page.png", "demo.png"]
    );
    assert!(listed.iter().all(|m| m.kept && m.kind == "image"));

    assert!(activity.delete_thread(&thread).unwrap());
    assert!(
        !media::thread_dir(data.path(), &thread).exists(),
        "nothing outlives the thread"
    );
}

#[test]
fn a_thread_over_its_cap_drops_its_oldest_media_and_says_so() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    let (thread, ..) = thread_in(&activity, work.path());
    let big = |n: u8| media::Kept {
        sha: format!("{n:02x}").repeat(32),
        mime: "image/png".into(),
        ext: "png".into(),
        kind: Kind::Image,
        bytes: media::THREAD_CAP * 6 / 10,
        name: format!("{n}.png"),
        source: "inline",
        from: None,
        kept: true,
    };
    activity.keep_media(&thread, &big(1)).unwrap();
    activity.keep_media(&thread, &big(2)).unwrap();
    let reader = Activity::open_read_only(data.path()).unwrap();
    let state: Vec<(String, i64)> = reader
        .prepare("SELECT name, kept FROM media WHERE thread_id=?1 ORDER BY created_at, rowid")
        .unwrap()
        .query_map([&thread], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(state, vec![("1.png".into(), 0), ("2.png".into(), 1)]);
}

#[test]
fn media_directories_of_threads_that_are_gone_are_swept() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    let (thread, ..) = thread_in(&activity, work.path());
    let reference = MediaRef {
        name: "a.png".into(),
        source: Source::Inline(PNG.to_vec()),
    };
    media::keep(data.path(), &thread, &reference).unwrap();
    media::keep(data.path(), "ghost", &reference).unwrap();
    activity.prune().unwrap();
    assert!(
        media::thread_dir(data.path(), &thread).exists(),
        "a live thread keeps its media"
    );
    assert!(
        !media::thread_dir(data.path(), "ghost").exists(),
        "a thread that is gone does not"
    );
}

/// ACP's own way to hand over a file is a `resource_link` block, in an agent's message or in a
/// tool's result. It is a name, not bytes: it is kept only if it points to media inside the
/// places an agent's words may point, as a path written in a reply is.
#[test]
fn a_resource_link_to_a_file_is_kept_when_it_points_inside_the_tree_and_ignored_elsewhere() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("clip.png"), [PNG, b"linked"].concat()).unwrap();
    std::fs::write(work.path().join("tool.png"), [PNG, b"from a tool"].concat()).unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    let (thread, turn, seat, attempt) = thread_in(&activity, work.path());
    {
        let mut recorder = Recorder::new(
            orochi::activity::share(Activity::open(data.path(), 30).unwrap()),
            Seat {
                thread: thread.clone(),
                turn,
                seat,
                attempt: Some(attempt),
            },
            true,
        );
        let link = |name: &str| {
            media::link_of(&serde_json::json!({"type": "resource_link", "name": name, "uri": format!("file://{}/{name}", work.path().display())}))
                .map(str::to_owned)
        };
        recorder.record(&ExecutionEvent::Progress(Progress::Named(
            link("clip.png").unwrap(),
        )));
        recorder.record(&ExecutionEvent::Progress(Progress::Named(
            "file:///etc/passwd.png".into(),
        )));
        recorder.record(&ExecutionEvent::Progress(Progress::Tool(Box::new(
            ToolUpdate {
                id: "call-1".into(),
                status: Some("completed".into()),
                output: Some(link("tool.png").unwrap()),
                ..Default::default()
            },
        ))));
        recorder.record(&ExecutionEvent::Finished);
    }
    let names: Vec<String> = activity
        .media(&thread)
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(names, ["clip.png", "tool.png"]);
    assert_eq!(
        media::link_of(&serde_json::json!({"type": "image", "uri": "file:///x.png"})),
        None,
        "only a resource_link is a link"
    );
}

/// A screenshot taken from a shell is shown though the command says nothing about it, wherever
/// the command put it; a listing that names pictures already there shows none of them.
#[test]
fn a_picture_a_command_made_is_shown_without_being_named_and_an_old_one_it_lists_is_not() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let shots = tempfile::tempdir().unwrap();
    let home = std::env::current_dir().unwrap();
    std::fs::create_dir(work.path().join("app")).unwrap();
    let write = |path: &Path, tail: &[u8]| std::fs::write(path, [PNG, tail].concat()).unwrap();
    let old = work.path().join("logo.png");
    write(&old, b"old");
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3_600);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(past)
        .unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    let (thread, turn, seat, attempt) = thread_in(&activity, work.path());
    let mut recorder = Recorder::new(
        orochi::activity::share(Activity::open(data.path(), 30).unwrap()),
        Seat {
            thread: thread.clone(),
            turn,
            seat,
            attempt: Some(attempt),
        },
        true,
    );
    let mut call = |id: &str, command: String, output: &str, end: &str, made: &dyn Fn()| {
        let mut say = |update: ToolUpdate| {
            recorder.record(&ExecutionEvent::Progress(Progress::Tool(Box::new(update))));
        };
        say(ToolUpdate {
            id: id.into(),
            status: Some("in_progress".into()),
            raw_input: Some(serde_json::json!({ "command": command })),
            ..Default::default()
        });
        made();
        say(ToolUpdate {
            id: id.into(),
            status: Some(end.into()),
            output: Some(output.into()),
            ..Default::default()
        });
    };
    let shot = shots.path().display().to_string();
    call("list", "ls".into(), "app\nlogo.png", "completed", &|| {});
    call(
        "quiet",
        format!("screencapture -x {shot}/one.png"),
        "",
        "completed",
        &|| {
            write(&shots.path().join("one.png"), b"1");
        },
    );
    call(
        "variable",
        format!("S={shot}; adb exec-out screencap -p > \"$S/two.png\""),
        "",
        "completed",
        &|| write(&shots.path().join("two.png"), b"2"),
    );
    call(
        "moved",
        "cd app && shoot three.png && false".into(),
        "Exit code 1",
        "failed",
        &|| write(&work.path().join("app/three.png"), b"3"),
    );
    // A folder the command moves to does not become a place Orochi may read.
    call(
        "outside",
        format!("cd {} && ls assets/brand/orochi.png", home.display()),
        "",
        "completed",
        &|| {},
    );
    let names: Vec<String> = activity
        .media(&thread)
        .unwrap()
        .into_iter()
        .map(|m| m.name)
        .collect();
    assert_eq!(names, ["one.png", "two.png", "three.png"]);
    // The rule for where a file may be, with one that is new and outside.
    let beyond = tempfile::tempdir().unwrap();
    write(&beyond.path().join("new.png"), b"x");
    let found = media::made_by(
        &format!("cd {} && shoot new.png", beyond.path().display()),
        "",
        work.path(),
        &[work.path().to_path_buf()],
        0,
    );
    assert!(found.is_empty(), "{found:?}");
}
