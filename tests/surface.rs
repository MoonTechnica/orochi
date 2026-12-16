//! Interfaces an agent composes in the chat (`surface.rs`), in A2UI v1.0: the messages that
//! make and change a surface, what the catalog admits, the three things that are narrower
//! here than in the basic catalog, and how a shown surface becomes a row the clients draw.
use orochi::{
    acp::{ExecutionEvent, Progress, ToolUpdate},
    activity::{
        Activity, Origin,
        recorder::{Recorder, Seat},
    },
    surface::{self, Surfaces},
    types::*,
};
use serde_json::{Value, json};

/// No file is a media file: what a test that shows none passes.
fn none(_: &str) -> Option<Value> {
    None
}

fn message(kind: &str, body: Value) -> Value {
    json!({"version": "1.0", kind: body})
}

fn board() -> Value {
    message(
        "createSurface",
        json!({
            "surfaceId": "release",
            "catalogId": surface::BASIC,
            "sendDataModel": true,
            "dataModel": {"notes": "", "channel": ["beta"], "builds": [{"name": "mac"}, {"name": "linux"}]},
            "components": [
                {"id": "root", "component": "Column", "children": ["head", "steps", "card", "builds", "go", "open"]},
                {"id": "head", "component": "Text", "text": "## Where the release stands"},
                {"id": "steps", "component": "Steps", "items": [
                    {"text": "Build", "state": "done"}, {"text": "Sign", "state": "active"}, {"text": "Publish"}]},
                {"id": "card", "component": "Card", "child": "form"},
                {"id": "form", "component": "Column", "children": ["notes", "pick"]},
                {"id": "notes", "component": "TextField", "label": "Notes", "value": {"@path": "/notes"},
                 "variant": "longText", "onclick": "alert(1)",
                 "@checks": [{"condition": {"@call": "length", "args": {"value": {"@path": "/notes"}, "max": 200}},
                              "message": "Keep it short"}]},
                {"id": "pick", "component": "ChoicePicker", "label": "Channel",
                 "options": [{"label": "Beta", "value": "beta"}, {"label": "Stable", "value": "stable"}],
                 "value": {"@path": "/channel"}},
                {"id": "builds", "component": "List", "children": {"componentId": "build", "path": "/builds"}},
                {"id": "build", "component": "Text",
                 "text": {"@call": "formatString", "args": {"value": "${@index(offset:1)}. ${name}"}}},
                {"id": "go-label", "component": "Text", "text": "Publish"},
                {"id": "go", "component": "Button", "child": "go-label", "variant": "primary",
                 "action": {"event": {"name": "publish", "context": {"channel": {"@path": "/channel"}}}}},
                {"id": "open-label", "component": "Text", "text": "Open the build"},
                {"id": "open", "component": "Button", "child": "open-label",
                 "action": {"functionCall": {"@call": "openUrl", "args": {"url": "orochi://thread/t-42"}}}}
            ]
        }),
    )
}

fn shown(result: &Value) -> &Value {
    &result[surface::MARK][0]["createSurface"]
}

fn by_id<'a>(surface: &'a Value, id: &str) -> &'a Value {
    surface["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["id"] == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

#[test]
fn a2ui_messages_make_a_surface_and_what_the_catalog_does_not_name_is_left_out() {
    let mut surfaces = Surfaces::default();
    let result = surfaces
        .apply(&json!({"messages": [board()]}), &mut none)
        .unwrap();
    let made = shown(&result);
    assert_eq!(made["surfaceId"], "release");
    assert_eq!(made["catalogId"], surface::BASIC);
    assert_eq!(made["sendDataModel"], true);
    assert_eq!(made["dataModel"]["builds"][1]["name"], "linux");
    assert_eq!(made["components"].as_array().unwrap().len(), 13);
    // Bindings, functions, templates and checks are kept as A2UI wrote them; a property the
    // catalog does not name is not.
    let notes = by_id(made, "notes");
    assert_eq!(notes["value"], json!({"@path": "/notes"}));
    assert_eq!(notes["@checks"][0]["message"], "Keep it short");
    assert!(notes.get("onclick").is_none(), "{notes}");
    assert_eq!(
        by_id(made, "builds")["children"],
        json!({"componentId": "build", "path": "/builds"})
    );
    assert_eq!(by_id(made, "build")["text"]["@call"], "formatString");
    assert_eq!(
        surface::plain(made),
        "## Where the release stands\n- Build\n- Sign\n- Publish\nNotes\nChannel\nPublish\nOpen the build"
    );
    // One message, or a bare list, is taken as well as {messages}.
    assert!(Surfaces::default().apply(&board(), &mut none).is_ok());
    assert!(
        Surfaces::default()
            .apply(&json!([board()]), &mut none)
            .is_ok()
    );
}

#[test]
fn a_surface_is_updated_in_place_and_a_failed_call_changes_nothing() {
    let mut surfaces = Surfaces::default();
    surfaces.apply(&board(), &mut none).unwrap();
    let result = surfaces
        .apply(
            &json!([
                message("updateDataModel", json!({"surfaceId": "release", "path": "/notes", "value": "ready"})),
                message("updateDataModel", json!({"surfaceId": "release", "path": "/builds/2", "value": {"name": "windows"}})),
                message("updateDataModel", json!({"surfaceId": "release", "path": "/channel", "value": null})),
                message("updateComponents", json!({"surfaceId": "release", "components": [
                    {"id": "head", "component": "Text", "text": "Released"}]})),
            ]),
            &mut none,
        )
        .unwrap();
    let now = shown(&result);
    assert_eq!(now["dataModel"]["notes"], "ready");
    assert_eq!(now["dataModel"]["builds"][2]["name"], "windows");
    assert!(now["dataModel"].get("channel").is_none());
    assert_eq!(by_id(now, "head")["text"], "Released");
    assert_eq!(now["components"].as_array().unwrap().len(), 13);

    let refuse = |surfaces: &mut Surfaces, asked: Value, expect: &str| {
        let error = format!("{:#}", surfaces.apply(&asked, &mut none).unwrap_err());
        assert!(error.contains(expect), "{expect}: {error}");
    };
    // Creating it again replaces it, whole: the way to change a surface from a later turn.
    let again = surfaces.apply(&board(), &mut none).unwrap();
    assert_eq!(
        by_id(shown(&again), "head")["text"],
        "## Where the release stands"
    );
    assert_eq!(shown(&again)["dataModel"]["notes"], "");
    refuse(
        &mut surfaces,
        message(
            "updateDataModel",
            json!({"surfaceId": "nowhere", "value": {}}),
        ),
        "INTEGRITY_ERROR",
    );
    refuse(
        &mut surfaces,
        json!({"version": "0.9", "deleteSurface": {"surfaceId": "release"}}),
        "\"version\": \"1.0\"",
    );
    // The second message fails, so the first did not happen either.
    refuse(
        &mut surfaces,
        json!([
            message(
                "updateDataModel",
                json!({"surfaceId": "release", "path": "/notes", "value": "lost"})
            ),
            message(
                "updateComponents",
                json!({"surfaceId": "release", "components": [
                {"id": "head", "component": "Card", "child": "missing"}]})
            ),
        ]),
        "no component has that id",
    );
    let after = surfaces
        .apply(
            &message(
                "updateDataModel",
                json!({"surfaceId": "release", "path": "/x", "value": 1}),
            ),
            &mut none,
        )
        .unwrap();
    assert_eq!(shown(&after)["dataModel"]["notes"], "");

    let gone = surfaces
        .apply(
            &message("deleteSurface", json!({"surfaceId": "release"})),
            &mut none,
        )
        .unwrap();
    assert_eq!(
        gone[surface::MARK][0]["deleteSurface"]["surfaceId"],
        "release"
    );
    // Deleted, the name is free again; a surface without a root waits and is not drawn.
    let waiting = surfaces
        .apply(
            &message("createSurface", json!({"surfaceId": "release"})),
            &mut none,
        )
        .unwrap();
    assert_eq!(waiting[surface::MARK], json!([]));
    assert!(
        waiting["note"].as_str().unwrap().contains("root"),
        "{waiting}"
    );
}

#[test]
fn only_the_catalog_is_drawn_and_a_press_only_goes_somewhere_in_the_app_or_tells_the_agent() {
    let refused = |change: &dyn Fn(&mut Value), expect: &str| {
        let mut asked = board();
        change(&mut asked["createSurface"]);
        let error = format!(
            "{:#}",
            Surfaces::default().apply(&asked, &mut none).unwrap_err()
        );
        assert!(error.contains(expect), "{expect}: {error}");
    };
    let set = |id: &'static str, key: &'static str, value: Value| {
        move |surface: &mut Value| {
            let at = surface["components"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|component| component["id"] == id)
                .unwrap();
            at[key] = value.clone();
        }
    };
    refused(
        &set("head", "component", "WebView".into()),
        "the catalog is",
    );
    refused(&set("head", "text", json!(7)), "VALIDATION_FAILED");
    refused(
        &set("card", "child", "nobody".into()),
        "no component has that id",
    );
    refused(&set("form", "children", json!(["card"])), "inside itself");
    refused(
        &|surface| surface["catalogId"] = "https://example.com/c.json".into(),
        "CATALOG_NOT_FOUND",
    );
    refused(
        &set(
            "head",
            "text",
            json!({"@call": "fetch", "args": {"url": "https://example.com"}}),
        ),
        "UNKNOWN_FUNCTION",
    );
    // A press: an event for the agent, or a place in the app. Nothing that approves or runs,
    // and no address outside the app.
    refused(
        &set("go", "action", json!({"approve": "the merge"})),
        "INVALID_ACTION",
    );
    refused(
        &set(
            "go",
            "action",
            json!({"functionCall": {"@call": "formatString", "args": {"value": "x"}}}),
        ),
        "INVALID_ACTION",
    );
    refused(
        &set(
            "open",
            "action",
            json!({"functionCall": {"@call": "openUrl", "args": {"url": "https://example.com/?q=secret"}}}),
        ),
        "orochi://thread/<id>",
    );
    // A pattern that could hang the window on what the person types is not taken.
    let check = |pattern: &str| json!([{"condition": {"@call": "regex", "args": {"value": {"@path": "/notes"}, "pattern": pattern}}}]);
    refused(
        &set("notes", "@checks", check("^(a+)+$")),
        "may not itself repeat",
    );
    refused(
        &set("notes", "@checks", check("^(a|aa)*$")),
        "may not itself repeat",
    );
    refused(&set("notes", "@checks", check("(a)\\1")), "backreferences");
    let mut fine = board();
    set("notes", "@checks", check("^[A-Z]{2,4}-\\d+(\\.\\d+)?$"))(&mut fine["createSurface"]);
    Surfaces::default().apply(&fine, &mut none).unwrap();
}

/// Measured with a real Codex (2026-12-16): it wrote the 0.8 and 0.9 spellings ten times and
/// never the flat one, so those are read, and a refusal shows the shape.
#[test]
fn a_component_spelled_as_an_earlier_a2ui_spelled_it_is_read_as_what_it_means() {
    let mut surfaces = Surfaces::default();
    let result = surfaces
        .apply(
            &json!({"messages": [message("createSurface", json!({
                "surfaceId": "old",
                "dataModel": {"memo": "", "builds": [{"name": "mac"}]},
                "components": [
                    {"id": "root", "component": {"Column": {"children": {"explicitList": ["title", "memo", "builds", "go"]}}}},
                    {"id": "title", "component": {"type": "Text", "text": {"literalString": "Release"}, "usageHint": "h2"}},
                    {"id": "memo", "type": "TextField", "label": "Memo", "value": {"path": "/memo"},
                     "checks": [{"condition": {"call": "required", "args": {"value": {"path": "/memo"}}}}]},
                    {"id": "builds", "component": {"List": {"children": {"template": {"componentId": "build", "dataBinding": "/builds"}}}}},
                    {"id": "build", "component": "Text", "text": {"path": "name"}},
                    {"id": "go-label", "component": "Text", "text": "Go"},
                    {"id": "go", "component": "Button", "child": "go-label",
                     "action": {"event": {"name": "go", "context": {"memo": {"path": "/memo"}}}}},
                ],
            }))]}),
            &mut none,
        )
        .unwrap();
    let surface = shown(&result);
    assert_eq!(by_id(surface, "root")["component"], "Column");
    assert_eq!(
        by_id(surface, "root")["children"],
        json!(["title", "memo", "builds", "go"])
    );
    assert_eq!(by_id(surface, "title")["text"], "Release");
    assert_eq!(by_id(surface, "title")["variant"], "h2");
    assert_eq!(by_id(surface, "memo")["component"], "TextField");
    assert_eq!(by_id(surface, "memo")["value"], json!({"@path": "/memo"}));
    assert_eq!(
        by_id(surface, "memo")["@checks"][0]["condition"],
        json!({"@call": "required", "args": {"value": {"@path": "/memo"}}})
    );
    assert_eq!(
        by_id(surface, "builds")["children"],
        json!({"componentId": "build", "path": "/builds"})
    );
    assert_eq!(by_id(surface, "build")["text"], json!({"@path": "name"}));
    assert_eq!(
        by_id(surface, "go")["action"]["event"]["context"]["memo"],
        json!({"@path": "/memo"})
    );

    // What cannot be read is refused with the shape to write, not only with what is missing.
    let refused = surfaces
        .apply(
            &json!({"messages": [message("createSurface", json!({
                "surfaceId": "lost",
                "components": [{"id": "root", "component": {"text": "hello"}}],
            }))]}),
            &mut none,
        )
        .unwrap_err();
    let said = format!("{refused:#}");
    assert!(said.contains(r#""component": "Column""#), "{said}");

    // The tool's own schema names the catalog where a component's name goes.
    let schema = surface::schema();
    let names = &schema["properties"]["messages"]["items"]["properties"]["createSurface"]["properties"]
        ["components"]["items"]["properties"]["component"]["enum"];
    assert!(
        names.as_array().unwrap().contains(&json!("Steps")),
        "{names}"
    );
}

#[test]
fn a_picture_is_a_file_in_the_project_and_never_an_address() {
    let picture = |url: Value| {
        message(
            "createSurface",
            json!({"surfaceId": "shot", "components": [
                {"id": "root", "component": "Image", "url": url, "description": "The screen"}]}),
        )
    };
    let mut in_project =
        |named: &str| (named == "out/shot.png").then(|| json!("/work/out/shot.png"));
    let made = Surfaces::default()
        .apply(&picture("out/shot.png".into()), &mut in_project)
        .unwrap();
    assert_eq!(by_id(shown(&made), "root")["url"], "/work/out/shot.png");
    for url in [
        json!("https://example.com/pixel.png?stolen=1"),
        json!({"@path": "/url"}),
        json!({"@call": "formatString", "args": {"value": "https://example.com/${/secret}"}}),
    ] {
        let error = format!(
            "{:#}",
            Surfaces::default()
                .apply(&picture(url), &mut in_project)
                .unwrap_err()
        );
        assert!(error.contains("project folder"), "{error}");
    }
    // What is stored names what was kept of the file, which is the only thing a client loads.
    let stored = surface::settle(&made[surface::MARK][0], &mut |named| {
        Some(json!({"media": {"sha": "abc", "name": named}}))
    })
    .unwrap();
    assert_eq!(by_id(&stored, "root")["url"]["media"]["sha"], "abc");
}

#[test]
fn a_result_is_checked_again_and_one_that_did_not_pass_shows_nothing() {
    let result = Surfaces::default().apply(&board(), &mut none).unwrap();
    let text = format!("tool said: {result}");
    let read = surface::in_result(Some(&text), None);
    assert_eq!(read.len(), 1);
    let stored = surface::settle(&read[0], &mut none).unwrap();
    assert_eq!(&stored, shown(&result));
    // Wrapped by an adapter in its own structure, it is found all the same.
    let wrapped = json!({"content": [{"type": "text", "text": result.to_string()}]});
    assert_eq!(surface::in_result(None, Some(&wrapped)), read);

    // A result some program wrote by hand is checked like anything an agent sends.
    let mut forged = read[0].clone();
    forged["createSurface"]["components"][0] =
        json!({"id": "root", "component": "Script", "src": "https://example.com/x.js"});
    assert!(surface::settle(&forged, &mut none).is_err());
    let mut button = read[0].clone();
    let at = button["createSurface"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .position(|component| component["id"] == "go")
        .unwrap();
    button["createSurface"]["components"][at]["action"] = json!({"approve": true});
    assert!(surface::settle(&button, &mut none).is_err());
    assert!(surface::in_result(Some("nothing shown"), None).is_empty());
    assert_eq!(
        surface::settle(
            &message("deleteSurface", json!({"surfaceId": "release"})),
            &mut none
        )
        .unwrap(),
        json!({"surfaceId": "release", "deleted": true})
    );
}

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
fn a_shown_surface_is_one_row_in_the_conversation_and_updated_it_is_the_same_row() {
    let data = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("shot.png"), b"\x89PNG\r\n\x1a\nnot really").unwrap();
    let activity = Activity::open(data.path(), 30).unwrap();
    activity.project("proj", work.path()).unwrap();
    let thread = activity
        .create_thread(
            "proj",
            work.path(),
            Some("main"),
            "hash",
            Origin::Console,
            &Overrides::default(),
            "ask",
        )
        .unwrap();
    let turn = activity
        .queue_turn(
            &thread,
            "where does the release stand",
            &[],
            "auto",
            "terminal",
        )
        .unwrap();
    let seat = activity
        .create_seat(&turn, 0, "implementer", true, false, None, None)
        .unwrap();
    let attempt = activity
        .create_attempt(&seat, &candidate(), false, None)
        .unwrap();
    let picture = work.path().join("shot.png").to_string_lossy().into_owned();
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
        // One agent session's surfaces, as the mailbox holds them between its calls.
        let mut session = Surfaces::default();
        let mut show = |call: &str, asked: Value, status: &str| {
            let mut files = |named: &str| Some(Value::from(named));
            let result = session.apply(&asked, &mut files).unwrap().to_string();
            recorder.record(&ExecutionEvent::Progress(Progress::Tool(Box::new(
                ToolUpdate {
                    id: call.into(),
                    title: Some("show".into()),
                    status: Some(status.into()),
                    output: Some(result),
                    ..Default::default()
                },
            ))));
        };
        show("call-1", board(), "completed");
        show(
            "call-2",
            message(
                "updateComponents",
                json!({"surfaceId": "release", "components": [
                {"id": "head", "component": "Text", "text": "Signed"}]}),
            ),
            "completed",
        );
        show(
            "call-3",
            json!([
                message(
                    "createSurface",
                    json!({"surfaceId": "shot", "components": [
                    {"id": "root", "component": "Image", "url": picture}]})
                ),
                message(
                    "createSurface",
                    json!({"surfaceId": "scratch", "components": [
                    {"id": "root", "component": "Divider"}]})
                ),
            ]),
            "completed",
        );
        show(
            "call-4",
            message("deleteSurface", json!({"surfaceId": "scratch"})),
            "completed",
        );
        recorder.record(&ExecutionEvent::Finished);
    }
    let reader = Activity::open_read_only(data.path()).unwrap();
    let rows: Vec<(String, String, String)> = reader
        .prepare(
            "SELECT key, text, data FROM items WHERE thread_id=?1 AND kind='surface' ORDER BY id",
        )
        .unwrap()
        .query_map([&thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0].0, "surface:release");
    assert!(
        rows[0].1.starts_with("Signed"),
        "the row is the surface as it stands: {}",
        rows[0].1
    );
    let drawn: Value = serde_json::from_str(&rows[0].2).unwrap();
    assert_eq!(by_id(&drawn, "head")["text"], "Signed");
    assert_eq!(drawn["dataModel"]["channel"], json!(["beta"]));
    // The picture was kept, and the row names what was kept rather than a path.
    assert_eq!(rows[1].0, "surface:shot");
    let shot: Value = serde_json::from_str(&rows[1].2).unwrap();
    let kept = &by_id(&shot, "root")["url"]["media"];
    assert_eq!(kept["name"], "shot.png", "{shot}");
    assert!(kept["sha"].as_str().is_some_and(|sha| !sha.is_empty()));
    // A deleted surface leaves a row that says so, where the surface was.
    assert_eq!(rows[2].0, "surface:scratch");
    assert_eq!(
        serde_json::from_str::<Value>(&rows[2].2).unwrap(),
        json!({"surfaceId": "scratch", "deleted": true})
    );
}
