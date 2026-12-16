//! Interfaces an agent composes in the chat (the mailbox's `show`), spoken in A2UI v1.0: the
//! agent sends `createSurface` / `updateComponents` / `updateDataModel` / `deleteSurface`
//! messages, a flat list of components naming their children by id over a data model, and the
//! window and the phone each draw it with components of their own (`a2ui.js` is how both read
//! one).
//!
//! The catalog is Orochi's (`OROCHI`): every component and function of A2UI's basic catalog,
//! and six of its own. Three things are narrower than the basic catalog, each on purpose,
//! because agent output follows the repository's content: an Image, Video or AudioPlayer shows
//! only a file in the project folder (an address is never loaded: a URL an agent wrote can
//! carry what it read); `openUrl` opens only a conversation or a project in the app; and a
//! button can do nothing but that or send its action to the agent as the person's next
//! message. Nothing an agent draws can approve, run or write anything.
//!
//! What is stored and drawn is what passed `apply`, never what the agent sent.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex};

/// The key a tool result carries the surfaces a call changed under; the recorder looks for it.
pub const MARK: &str = "orochi_surface";
pub const VERSION: &str = "1.0";
pub const BASIC: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
pub const OROCHI: &str = "https://orochi.dev/a2ui/catalogs/chat/v1/catalog.json";
pub const MAX_COMPONENTS: usize = 200;
pub const MAX_DEPTH: usize = 24;
const MAX_MESSAGES: usize = 20;
const MAX_TEXT: usize = 4_000;
const MAX_CODE: usize = 8_000;
const MAX_LABEL: usize = 200;
const MAX_ID: usize = 80;
const MAX_DATA: usize = 16_000;
const MAX_LIST: usize = 50;
const MAX_NEST: usize = 8;

const TONES: &[&str] = &["neutral", "info", "success", "warning", "danger"];
const FUNCTIONS: &[&str] = &[
    "@index",
    "required",
    "regex",
    "length",
    "numeric",
    "email",
    "formatString",
    "formatNumber",
    "formatCurrency",
    "formatDate",
    "pluralize",
    "and",
    "or",
    "not",
];
const CHECKABLE: &[&str] = &[
    "Button",
    "TextField",
    "CheckBox",
    "ChoicePicker",
    "Slider",
    "DateTimeInput",
];
const ICONS: &[&str] = &[
    "accountCircle",
    "add",
    "arrowBack",
    "arrowForward",
    "attachFile",
    "calendarToday",
    "call",
    "camera",
    "check",
    "close",
    "delete",
    "download",
    "edit",
    "event",
    "error",
    "fastForward",
    "favorite",
    "favoriteOff",
    "folder",
    "help",
    "home",
    "info",
    "locationOn",
    "lock",
    "lockOpen",
    "mail",
    "menu",
    "moreVert",
    "moreHoriz",
    "notificationsOff",
    "notifications",
    "pause",
    "payment",
    "person",
    "phone",
    "photo",
    "play",
    "print",
    "refresh",
    "rewind",
    "search",
    "send",
    "settings",
    "share",
    "shoppingCart",
    "skipNext",
    "skipPrevious",
    "star",
    "starHalf",
    "starOff",
    "stop",
    "upload",
    "visibility",
    "visibilityOff",
    "volumeDown",
    "volumeMute",
    "volumeOff",
    "volumeUp",
    "warning",
];

/// What a property holds. `Text`, `Number`, `Flag`, `Strings` and `Scalar` are A2UI's dynamic
/// values: a literal, a `{"@path"}` binding or a `{"@call"}`.
#[derive(Clone, Copy)]
enum P {
    Text(usize),
    Number,
    Flag,
    Strings,
    Scalar,
    OneOf(&'static [&'static str]),
    Bool,
    Num,
    Int,
    Word,
    Child,
    Children,
    Tabs,
    Action,
    Options,
    Icon,
    Url,
    Steps,
    Cells,
    Rows,
}

struct Prop(&'static str, P, bool);

const JUSTIFY: P = P::OneOf(&[
    "start",
    "center",
    "end",
    "spaceBetween",
    "spaceAround",
    "spaceEvenly",
    "stretch",
]);
const ALIGN: P = P::OneOf(&["start", "center", "end", "stretch"]);
const LABEL: P = P::Text(MAX_LABEL);

/// The catalog: the basic catalog's eighteen components as it defines them, then Orochi's six.
const COMPONENTS: &[(&str, &[Prop])] = &[
    (
        "Text",
        &[
            Prop("text", P::Text(MAX_TEXT), true),
            Prop(
                "variant",
                P::OneOf(&["caption", "body", "h1", "h2", "h3", "h4", "h5"]),
                false,
            ),
        ],
    ),
    (
        "Image",
        &[
            Prop("url", P::Url, true),
            Prop("description", LABEL, false),
            Prop(
                "fit",
                P::OneOf(&["contain", "cover", "fill", "none", "scaleDown"]),
                false,
            ),
            Prop(
                "variant",
                P::OneOf(&[
                    "icon",
                    "avatar",
                    "smallFeature",
                    "mediumFeature",
                    "largeFeature",
                    "header",
                ]),
                false,
            ),
        ],
    ),
    ("Icon", &[Prop("name", P::Icon, true)]),
    (
        "Video",
        &[Prop("url", P::Url, true), Prop("posterUrl", P::Url, false)],
    ),
    (
        "AudioPlayer",
        &[Prop("url", P::Url, true), Prop("description", LABEL, false)],
    ),
    (
        "Row",
        &[
            Prop("children", P::Children, true),
            Prop("justify", JUSTIFY, false),
            Prop("align", ALIGN, false),
        ],
    ),
    (
        "Column",
        &[
            Prop("children", P::Children, true),
            Prop("justify", JUSTIFY, false),
            Prop("align", ALIGN, false),
        ],
    ),
    (
        "List",
        &[
            Prop("children", P::Children, true),
            Prop("direction", P::OneOf(&["vertical", "horizontal"]), false),
            Prop("align", ALIGN, false),
        ],
    ),
    ("Card", &[Prop("child", P::Child, true)]),
    ("Tabs", &[Prop("tabs", P::Tabs, true)]),
    (
        "Modal",
        &[
            Prop("trigger", P::Child, true),
            Prop("content", P::Child, true),
        ],
    ),
    (
        "Divider",
        &[Prop("axis", P::OneOf(&["horizontal", "vertical"]), false)],
    ),
    (
        "Button",
        &[
            Prop("child", P::Child, true),
            Prop(
                "variant",
                P::OneOf(&["default", "primary", "borderless"]),
                false,
            ),
            Prop("action", P::Action, true),
        ],
    ),
    (
        "TextField",
        &[
            Prop("label", LABEL, true),
            Prop("value", P::Text(MAX_TEXT), true),
            Prop("placeholder", LABEL, false),
            Prop(
                "variant",
                P::OneOf(&["longText", "number", "shortText", "obscured"]),
                false,
            ),
        ],
    ),
    (
        "CheckBox",
        &[Prop("label", LABEL, true), Prop("value", P::Flag, true)],
    ),
    (
        "ChoicePicker",
        &[
            Prop("label", LABEL, false),
            Prop(
                "variant",
                P::OneOf(&["multipleSelection", "mutuallyExclusive"]),
                false,
            ),
            Prop("options", P::Options, true),
            Prop("value", P::Strings, true),
            Prop("displayStyle", P::OneOf(&["checkbox", "chips"]), false),
            Prop("filterable", P::Bool, false),
        ],
    ),
    (
        "Slider",
        &[
            Prop("label", LABEL, false),
            Prop("min", P::Num, false),
            Prop("max", P::Num, true),
            Prop("value", P::Number, true),
            Prop("steps", P::Int, false),
        ],
    ),
    (
        "DateTimeInput",
        &[
            Prop("value", P::Text(40), true),
            Prop("enableDate", P::Bool, false),
            Prop("enableTime", P::Bool, false),
            Prop("min", P::Text(40), false),
            Prop("max", P::Text(40), false),
            Prop("label", LABEL, false),
        ],
    ),
    (
        "Code",
        &[
            Prop("text", P::Text(MAX_CODE), true),
            Prop("language", P::Word, false),
        ],
    ),
    (
        "Badge",
        &[
            Prop("text", LABEL, true),
            Prop("tone", P::OneOf(TONES), false),
        ],
    ),
    (
        "Stat",
        &[
            Prop("label", LABEL, true),
            Prop("value", P::Scalar, true),
            Prop("tone", P::OneOf(TONES), false),
        ],
    ),
    (
        "Progress",
        &[Prop("value", P::Number, true), Prop("label", LABEL, false)],
    ),
    ("Steps", &[Prop("items", P::Steps, true)]),
    (
        "Table",
        &[Prop("columns", P::Cells, true), Prop("rows", P::Rows, true)],
    ),
];

/// Every component that may be drawn, by name.
pub fn catalog() -> Vec<&'static str> {
    COMPONENTS.iter().map(|(name, _)| *name).collect()
}

/// What an agent is told about the format, as the tool's description.
pub const GUIDE: &str = "Draw an interface in the person's chat with A2UI v1.0: use it when a layout says it better than prose (a status board, options to choose from, a form, a comparison, a summary of results), and write prose otherwise. `messages` is a list of A2UI server-to-client messages, each with \"version\": \"1.0\" and exactly one of createSurface {surfaceId, catalogId?, sendDataModel?, components?, dataModel?}, updateComponents {surfaceId, components}, updateDataModel {surfaceId, path?, value} (null deletes) and deleteSurface {surfaceId}. `components` is a flat list: each is one object with a unique `id`, `component` (the component's name, a string) and that component's properties beside them; it names its children by id, and one must have the id `root`. For example: {\"messages\": [{\"version\": \"1.0\", \"createSurface\": {\"surfaceId\": \"status\", \"sendDataModel\": true, \"dataModel\": {\"note\": \"\"}, \"components\": [{\"id\": \"root\", \"component\": \"Column\", \"children\": [\"title\", \"note\", \"go\"]}, {\"id\": \"title\", \"component\": \"Text\", \"text\": \"Release\", \"variant\": \"h2\"}, {\"id\": \"note\", \"component\": \"TextField\", \"label\": \"Note\", \"value\": {\"@path\": \"/note\"}}, {\"id\": \"go-label\", \"component\": \"Text\", \"text\": \"Publish\"}, {\"id\": \"go\", \"component\": \"Button\", \"child\": \"go-label\", \"variant\": \"primary\", \"action\": {\"event\": {\"name\": \"publish\", \"userMessage\": \"Publish it\"}}}]}}]}. A value is a literal, a binding {\"@path\": \"/json/pointer\"} into the data model, or a function {\"@call\": name, \"args\": {..}}; `children` may be a template {\"componentId\", \"path\"} over an array, inside which a path without a leading / is relative to the item. The catalog (https://orochi.dev/a2ui/catalogs/chat/v1/catalog.json) is A2UI's basic catalog, with the same properties and functions (Text {text (simple Markdown), variant: body|caption, and here also h1..h5}, Image, Icon, Video, AudioPlayer, Row, Column, List, Card {child}, Tabs, Modal, Divider, Button {child, variant, action}, TextField, CheckBox, ChoicePicker, Slider, DateTimeInput; required, regex, length, numeric, email, formatString, formatNumber, formatCurrency, formatDate, pluralize, and, or, not, openUrl; `@checks` on inputs and buttons), plus Code {text, language?}, Badge {text, tone?}, Stat {label, value, tone?}, Progress {value: 0..1, label?}, Steps {items: [{text, state: done|active|todo|failed}]} and Table {columns: [..], rows: [[..]]} (tone: neutral|info|success|warning|danger). Three things are narrower here: a media `url` is a picture, video or sound file in the project folder and never a web address; openUrl opens only orochi://thread/<id> or orochi://project/<id> (an ID a tool returned); and a Button's action is {\"event\": {name, context?, userMessage?}} or {\"functionCall\": openUrl}. An event reaches you as the person's next message: their words, what they entered, then a fenced ```a2ui block holding the A2UI action message (and, with sendDataModel, a second line with a2uiRendererDataModel). Change a surface with updateComponents and updateDataModel, or send createSurface again with the same surfaceId and the whole of it, which replaces what is shown in place (do that in a later turn, and never make a second surface under a new id for the same thing). Inputs and event buttons stop working once the person has said something after the surface, until you update it.";

/// The tool's input schema. It says the one thing the description alone did not get across:
/// a component is a flat object whose `component` is a name.
pub fn schema() -> Value {
    let components = json!({
        "type": "array",
        "description": "A flat list; one component has the id `root`.",
        "items": {
            "type": "object",
            "description": "One component: its id, its name in `component`, and that component's properties beside them (never nested under `component`).",
            "properties": {
                "id": {"type": "string"},
                "component": {"type": "string", "enum": catalog()},
            },
            "required": ["id", "component"],
        },
    });
    let id = json!({"type": "string", "pattern": "^[A-Za-z0-9_-]{1,40}$"});
    json!({
        "type": "object",
        "properties": {"messages": {
            "type": "array",
            "minItems": 1,
            "items": {
                "type": "object",
                "description": "One A2UI message: `version` and exactly one of createSurface, updateComponents, updateDataModel, deleteSurface.",
                "properties": {
                    "version": {"type": "string", "enum": [VERSION]},
                    "createSurface": {"type": "object", "properties": {
                        "surfaceId": id,
                        "catalogId": {"type": "string"},
                        "sendDataModel": {"type": "boolean"},
                        "dataModel": {"type": "object"},
                        "components": components,
                    }, "required": ["surfaceId"]},
                    "updateComponents": {"type": "object", "properties": {
                        "surfaceId": id,
                        "components": components,
                    }, "required": ["surfaceId", "components"]},
                    "updateDataModel": {"type": "object", "properties": {
                        "surfaceId": id,
                        "path": {"type": "string"},
                        "value": {},
                    }, "required": ["surfaceId"]},
                    "deleteSurface": {"type": "object", "properties": {"surfaceId": id}, "required": ["surfaceId"]},
                },
                "required": ["version"],
            },
        }},
        "required": ["messages"],
        "additionalProperties": false,
    })
}

/// What `files` makes of a literal media `url`: `None` refuses the surface.
pub type Files<'a> = dyn FnMut(&str) -> Option<Value> + 'a;

#[derive(Clone, Default)]
struct Held {
    catalog: String,
    send: bool,
    components: BTreeMap<String, Value>,
    data: Value,
}

/// The surfaces one agent session has created and not deleted.
#[derive(Clone, Default)]
pub struct Surfaces(BTreeMap<String, Held>);

static SESSIONS: LazyLock<Mutex<BTreeMap<String, Surfaces>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// The mailbox's `show` for one agent session: applies the messages to what that session has
/// shown and returns the tool's result.
pub fn show(session: &str, asked: &Value, files: &mut Files) -> Result<Value> {
    let mut sessions = SESSIONS.lock().unwrap_or_else(|held| held.into_inner());
    sessions
        .entry(session.to_owned())
        .or_default()
        .apply(asked, files)
}

impl Surfaces {
    /// Applies A2UI messages and returns the tool result: under `MARK`, each surface the call
    /// changed as it now stands (a whole `createSurface`, or a `deleteSurface`). A call that
    /// fails changes nothing.
    pub fn apply(&mut self, asked: &Value, files: &mut Files) -> Result<Value> {
        let listed: Vec<&Value> = match asked {
            Value::Array(list) => list.iter().collect(),
            Value::Object(map) if map.contains_key("messages") => asked["messages"]
                .as_array()
                .context("`messages` is a list of A2UI messages")?
                .iter()
                .collect(),
            Value::Object(_) => vec![asked],
            _ => bail!("`messages` is a list of A2UI messages"),
        };
        ensure!(!listed.is_empty(), "`messages` is empty");
        ensure!(
            listed.len() <= MAX_MESSAGES,
            "more than {MAX_MESSAGES} messages in one call"
        );
        let mut next = self.0.clone();
        let mut touched: Vec<String> = Vec::new();
        for message in listed {
            ensure!(
                message["version"].as_str() == Some(VERSION),
                "every message carries \"version\": \"{VERSION}\""
            );
            let kinds = [
                "createSurface",
                "updateComponents",
                "updateDataModel",
                "deleteSurface",
            ];
            let named: Vec<&str> = kinds
                .into_iter()
                .filter(|kind| message.get(kind).is_some())
                .collect();
            ensure!(
                named.len() == 1,
                "a message holds exactly one of {}",
                kinds.join(", ")
            );
            let body = &message[named[0]];
            let id = surface_id(body)?;
            match named[0] {
                "createSurface" => {
                    // A2UI makes a second createSurface of a shown id an error. Here it
                    // replaces the surface: an agent cannot know whether the process that
                    // held its surfaces is the one it is talking to now (a later turn may
                    // start another), and refused, a real Codex drew a second and a third
                    // board under new ids instead (measured 2026-12-16).
                    let catalog = body["catalogId"].as_str().unwrap_or(OROCHI);
                    ensure!(
                        [BASIC, OROCHI].contains(&catalog),
                        "CATALOG_NOT_FOUND: `catalogId` is {OROCHI} (which holds the basic catalog) or {BASIC}"
                    );
                    let mut held = Held {
                        catalog: catalog.to_owned(),
                        send: body["sendDataModel"].as_bool() == Some(true),
                        components: BTreeMap::new(),
                        data: json!({}),
                    };
                    if let Some(listed) = body.get("components").filter(|v| !v.is_null()) {
                        put(&mut held, listed, files)?;
                    }
                    if let Some(model) = body.get("dataModel").filter(|v| !v.is_null()) {
                        ensure!(model.is_object(), "`dataModel` is an object");
                        held.data = model.clone();
                    }
                    next.insert(id.clone(), held);
                }
                "updateComponents" => {
                    let held = next.get_mut(&id).with_context(|| unknown(&id))?;
                    put(held, &body["components"], files)?;
                }
                "updateDataModel" => {
                    let held = next.get_mut(&id).with_context(|| unknown(&id))?;
                    let value = body.get("value").context(
                        "updateDataModel needs `value` (null deletes what is at `path`)",
                    )?;
                    let path = body["path"].as_str().unwrap_or("/");
                    write(&mut held.data, path, value)?;
                }
                _ => {
                    next.remove(&id);
                }
            }
            if !touched.contains(&id) {
                touched.push(id);
            }
        }
        let mut out = Vec::new();
        let mut waiting = Vec::new();
        for id in &touched {
            let Some(held) = next.get(id) else {
                out.push(json!({"version": VERSION, "deleteSurface": {"surfaceId": id}}));
                continue;
            };
            ensure!(
                held.data.to_string().len() <= MAX_DATA,
                "the data model of `{id}` is larger than {MAX_DATA} bytes"
            );
            if !graph(id, held)? {
                waiting.push(id.as_str());
                continue;
            }
            out.push(json!({
                "version": VERSION,
                "createSurface": {
                    "surfaceId": id,
                    "catalogId": held.catalog,
                    "sendDataModel": held.send,
                    "components": held.components.values().collect::<Vec<_>>(),
                    "dataModel": held.data,
                },
            }));
        }
        let note = if waiting.is_empty() {
            "it is in the person's chat now; do not repeat its contents in your reply".to_owned()
        } else {
            format!(
                "not drawn yet, no component has the id `root`: {}",
                waiting.join(", ")
            )
        };
        self.0 = next;
        Ok(json!({ MARK: out, "note": note }))
    }
}

fn unknown(id: &str) -> String {
    format!(
        "INTEGRITY_ERROR: no surface `{id}` is held in this session (one from an earlier turn may be gone); send createSurface with the same surfaceId and the whole of it, which replaces what is shown"
    )
}

fn surface_id(body: &Value) -> Result<String> {
    let id = body["surfaceId"]
        .as_str()
        .context("a message names its `surfaceId`")?;
    ensure!(
        !id.is_empty()
            && id.len() <= 40
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "`surfaceId` is 1-40 characters of a-z, 0-9, - and _"
    );
    Ok(id.to_owned())
}

/// Checks each component and puts it in the surface under its id, replacing what had it.
fn put(held: &mut Held, listed: &Value, files: &mut Files) -> Result<()> {
    let listed = listed
        .as_array()
        .context("`components` is a list of components")?;
    for asked in listed {
        let cleaned = component(&earlier(asked), files)?;
        let id = cleaned["id"].as_str().unwrap_or_default().to_owned();
        held.components.insert(id, cleaned);
    }
    ensure!(
        held.components.len() <= MAX_COMPONENTS,
        "more than {MAX_COMPONENTS} components"
    );
    Ok(())
}

/// A JSON Pointer write as `updateDataModel` defines it: the whole model at `/`, an upsert
/// elsewhere, and `null` removing the key.
fn write(data: &mut Value, path: &str, value: &Value) -> Result<()> {
    if path.is_empty() || path == "/" {
        ensure!(value.is_object(), "the data model's root is an object here");
        *data = value.clone();
        return Ok(());
    }
    ensure!(
        path.starts_with('/') && path.len() <= MAX_LABEL,
        "`path` is a JSON Pointer such as /user/name"
    );
    let keys: Vec<String> = path[1..]
        .split('/')
        .map(|key| key.replace("~1", "/").replace("~0", "~"))
        .collect();
    ensure!(keys.len() <= MAX_NEST * 2, "`path` is too deep");
    let mut at = data;
    for (position, key) in keys.iter().enumerate() {
        let last = position + 1 == keys.len();
        // An upsert through a scalar replaces it, as writing the path would have.
        if !at.is_object() && !at.is_array() {
            *at = json!({});
        }
        match at {
            Value::Array(items) => {
                let index: usize = key
                    .parse()
                    .ok()
                    .filter(|index| *index <= items.len() && *index < 1_000)
                    .with_context(|| format!("`{path}`: `{key}` is not a place in that list"))?;
                if last {
                    if value.is_null() {
                        if index < items.len() {
                            items.remove(index);
                        }
                    } else if index == items.len() {
                        items.push(value.clone());
                    } else {
                        items[index] = value.clone();
                    }
                    return Ok(());
                }
                if index == items.len() {
                    items.push(json!({}));
                }
                at = &mut items[index];
            }
            Value::Object(map) => {
                if last {
                    if value.is_null() {
                        map.remove(key);
                    } else {
                        map.insert(key.clone(), value.clone());
                    }
                    return Ok(());
                }
                at = map.entry(key.clone()).or_insert_with(|| json!({}));
            }
            _ => unreachable!("made an object above"),
        }
    }
    Ok(())
}

/// The ids a component draws under itself.
fn below(component: &Value) -> Vec<&str> {
    let mut out = Vec::new();
    for key in ["child", "trigger", "content"] {
        out.extend(component[key].as_str());
    }
    match &component["children"] {
        Value::Array(ids) => out.extend(ids.iter().filter_map(Value::as_str)),
        template => out.extend(template["componentId"].as_str()),
    }
    if let Some(tabs) = component["tabs"].as_array() {
        out.extend(tabs.iter().filter_map(|tab| tab["child"].as_str()));
    }
    out
}

/// Whether the surface can be drawn (it has a `root`), after refusing a child that is not
/// there and a component that would be drawn inside itself.
fn graph(id: &str, held: &Held) -> Result<bool> {
    for (name, component) in &held.components {
        for child in below(component) {
            ensure!(
                held.components.contains_key(child),
                "`{id}`: `{name}` names `{child}`, and no component has that id"
            );
        }
    }
    fn descend<'a>(
        at: &'a str,
        held: &'a Held,
        trail: &mut Vec<&'a str>,
        cleared: &mut BTreeSet<&'a str>,
    ) -> Result<()> {
        if cleared.contains(at) {
            return Ok(());
        }
        ensure!(!trail.contains(&at), "`{at}` would be drawn inside itself");
        ensure!(
            trail.len() < MAX_DEPTH,
            "nested deeper than {MAX_DEPTH} levels"
        );
        trail.push(at);
        for child in below(&held.components[at]) {
            descend(child, held, trail, cleared)?;
        }
        trail.pop();
        cleared.insert(at);
        Ok(())
    }
    let mut cleared = BTreeSet::new();
    for name in held.components.keys() {
        descend(name, held, &mut Vec::new(), &mut cleared)?;
    }
    Ok(held.components.contains_key("root"))
}

/// A component written the way A2UI 0.8 or 0.9 spelled it, as 1.0 spells it. Agents learned
/// those versions (measured 2026-12-16: Codex nested the name under `component` and wrapped
/// children in `explicitList` ten times running, and never found the flat form), and each of
/// these spellings means one thing only, so reading them costs nothing a refusal would save.
fn earlier(asked: &Value) -> Value {
    let Value::Object(given) = asked else {
        return asked.clone();
    };
    let mut out = Map::new();
    for (key, value) in given {
        match (key.as_str(), value) {
            ("component", Value::Object(inner)) => {
                let (name, props) = match inner.get("type").and_then(Value::as_str) {
                    Some(name) => (Some(name.to_owned()), Some(inner)),
                    None => match inner.iter().next() {
                        Some((name, Value::Object(props))) if inner.len() == 1 => {
                            (Some(name.clone()), Some(props))
                        }
                        _ => (None, None),
                    },
                };
                if let (Some(name), Some(props)) = (name, props) {
                    out.insert("component".into(), name.into());
                    for (key, value) in props {
                        if key != "type" {
                            out.entry(spelled(key))
                                .or_insert_with(|| reworded(value, 0));
                        }
                    }
                }
            }
            ("type", Value::String(name)) if !given.contains_key("component") => {
                out.insert("component".into(), name.clone().into());
            }
            ("id" | "component", _) => {
                out.insert(key.clone(), value.clone());
            }
            _ => {
                out.insert(spelled(key), reworded(value, 0));
            }
        }
    }
    Value::Object(out)
}

fn spelled(key: &str) -> String {
    match key {
        "usageHint" => "variant",
        "checks" => "@checks",
        other => other,
    }
    .to_owned()
}

fn reworded(value: &Value, depth: usize) -> Value {
    if depth > MAX_NEST {
        return value.clone();
    }
    match value {
        Value::Array(items) => items.iter().map(|item| reworded(item, depth + 1)).collect(),
        Value::Object(map) => {
            if map.len() == 1 {
                let (key, inner) = map.iter().next().expect("one entry");
                match (key.as_str(), inner) {
                    (
                        "literalString" | "literalNumber" | "literalBoolean" | "literalArray"
                        | "explicitList",
                        _,
                    ) => return reworded(inner, depth + 1),
                    ("path", Value::String(path)) => return json!({"@path": path}),
                    ("template", Value::Object(template)) => {
                        return json!({
                            "componentId": template.get("componentId"),
                            "path": template.get("dataBinding").or(template.get("path")),
                        });
                    }
                    _ => {}
                }
            }
            if let (Some(Value::String(name)), false) = (map.get("call"), map.contains_key("@call"))
            {
                let mut out = Map::new();
                out.insert("@call".into(), name.clone().into());
                if let Some(args) = map.get("args") {
                    out.insert("args".into(), reworded(args, depth + 1));
                }
                return Value::Object(out);
            }
            map.iter()
                .map(|(key, inner)| (key.clone(), reworded(inner, depth + 1)))
                .collect::<Map<_, _>>()
                .into()
        }
        _ => value.clone(),
    }
}

/// One component with only what the catalog names left in it.
fn component(asked: &Value, files: &mut Files) -> Result<Value> {
    let id = asked["id"]
        .as_str()
        .context("every component needs a string `id`")?;
    ensure!(
        !id.is_empty() && id.len() <= MAX_ID && !id.chars().any(char::is_control),
        "an `id` is 1-{MAX_ID} characters"
    );
    let name = asked["component"]
        .as_str()
        .with_context(|| {
            format!(
                "`{id}`: `component` is the component's name, a string, with its properties beside it: {{\"id\": \"{id}\", \"component\": \"Column\", \"children\": [\"title\"]}}"
            )
        })?;
    let (_, props) = COMPONENTS
        .iter()
        .find(|(known, _)| *known == name)
        .with_context(|| {
            format!(
                "`{name}` is not a component; the catalog is {}",
                catalog().join(", ")
            )
        })?;
    if let Some(named) = asked["@catalogId"].as_str() {
        ensure!(
            [BASIC, OROCHI].contains(&named),
            "CATALOG_NOT_FOUND: `{id}`: `@catalogId` is {OROCHI} or {BASIC}"
        );
    }
    let mut out = Map::new();
    out.insert("id".into(), id.into());
    out.insert("component".into(), name.into());
    if let Some(weight) = asked["weight"]
        .as_f64()
        .filter(|w| (0.0..=100.0).contains(w))
    {
        out.insert("weight".into(), json!(weight));
    }
    for Prop(key, kind, required) in *props {
        let Some(value) = asked.get(*key).filter(|value| !value.is_null()) else {
            ensure!(!required, "`{id}` ({name}) needs `{key}`");
            continue;
        };
        let cleaned =
            property(*kind, value, files).with_context(|| format!("`{id}` ({name}): `{key}`"))?;
        out.insert((*key).into(), cleaned);
    }
    if CHECKABLE.contains(&name)
        && let Some(rules) = asked.get("@checks").filter(|value| !value.is_null())
    {
        let rules = rules
            .as_array()
            .with_context(|| format!("`{id}`: `@checks` is a list of rules"))?;
        ensure!(rules.len() <= 10, "`{id}`: more than 10 checks");
        let mut kept = Vec::new();
        for rule in rules {
            let condition = &rule["condition"];
            ensure!(
                condition.is_object(),
                "`{id}`: a check's `condition` is a binding or a function"
            );
            let mut one = Map::new();
            one.insert(
                "condition".into(),
                dynamic(condition, Want::Any, MAX_TEXT, 0)
                    .with_context(|| format!("`{id}`: a check's `condition`"))?,
            );
            if let Some(message) = rule["message"].as_str() {
                one.insert("message".into(), clip(message, MAX_LABEL).into());
            }
            kept.push(Value::Object(one));
        }
        out.insert("@checks".into(), kept.into());
    }
    if let Some(access) = asked
        .get("@accessibility")
        .filter(|value| value.is_object())
    {
        let mut kept = Map::new();
        for key in ["label", "description"] {
            if let Some(value) = access.get(key).filter(|value| !value.is_null()) {
                kept.insert(key.into(), dynamic(value, Want::Text, MAX_LABEL, 0)?);
            }
        }
        out.insert("@accessibility".into(), kept.into());
    }
    Ok(Value::Object(out))
}

fn child(value: &Value) -> Result<Value> {
    let id = value.as_str().context("names one component by its id")?;
    ensure!(
        !id.is_empty() && id.len() <= MAX_ID,
        "names one component by its id"
    );
    Ok(id.into())
}

fn property(kind: P, value: &Value, files: &mut Files) -> Result<Value> {
    Ok(match kind {
        P::Text(cap) => dynamic(value, Want::Text, cap, 0)?,
        P::Number => dynamic(value, Want::Number, 0, 0)?,
        P::Flag => dynamic(value, Want::Flag, 0, 0)?,
        P::Strings => dynamic(value, Want::Strings, MAX_LABEL, 0)?,
        P::Scalar => dynamic(value, Want::Scalar, MAX_LABEL, 0)?,
        P::OneOf(allowed) => {
            let word = value.as_str().unwrap_or_default();
            ensure!(allowed.contains(&word), "is one of {}", allowed.join(", "));
            word.into()
        }
        P::Bool => value.as_bool().context("is true or false")?.into(),
        P::Num => json!(value.as_f64().context("is a number")?),
        P::Int => json!(
            value
                .as_u64()
                .filter(|steps| (1..=1_000).contains(steps))
                .context("is a whole number from 1 to 1000")?
        ),
        P::Word => {
            let word = value.as_str().unwrap_or_default();
            ensure!(
                !word.is_empty()
                    && word.len() <= 20
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+-#._".contains(&b)),
                "is a short name such as rust"
            );
            word.into()
        }
        P::Child => child(value)?,
        P::Children => match value {
            Value::Array(ids) => {
                ensure!(ids.len() <= MAX_COMPONENTS, "has too many children");
                ids.iter().map(child).collect::<Result<Vec<_>>>()?.into()
            }
            Value::Object(_) => {
                let path = value["path"]
                    .as_str()
                    .context("a template is {\"componentId\", \"path\"}")?;
                json!({"componentId": child(&value["componentId"])?, "path": pointer(path)?})
            }
            _ => bail!("is a list of ids, or a template {{\"componentId\", \"path\"}}"),
        },
        P::Tabs => {
            let tabs = value.as_array().context("is a list of {title, child}")?;
            ensure!(!tabs.is_empty() && tabs.len() <= 12, "is 1 to 12 tabs");
            let mut kept = Vec::new();
            for tab in tabs {
                kept.push(json!({
                    "title": dynamic(&tab["title"], Want::Text, MAX_LABEL, 0)
                        .context("a tab needs a `title`")?,
                    "child": child(&tab["child"]).context("a tab needs a `child`")?,
                }));
            }
            kept.into()
        }
        P::Action => action(value)?,
        P::Options => {
            let options = value.as_array().context("is a list of {label, value}")?;
            ensure!(
                !options.is_empty() && options.len() <= MAX_LIST,
                "is 1 to {MAX_LIST} options"
            );
            let mut kept = Vec::new();
            for option in options {
                let chosen = option["value"]
                    .as_str()
                    .context("an option needs a string `value`")?;
                kept.push(json!({
                    "label": dynamic(&option["label"], Want::Text, MAX_LABEL, 0)
                        .context("an option needs a `label`")?,
                    "value": clip(chosen, MAX_LABEL),
                }));
            }
            kept.into()
        }
        P::Icon => match value {
            Value::String(name) => {
                ensure!(
                    ICONS.contains(&name.as_str()),
                    "is one of {}",
                    ICONS.join(", ")
                );
                name.as_str().into()
            }
            Value::Object(map) if map.contains_key("svgPath") => {
                let path = dynamic(&value["svgPath"], Want::Text, 2_000, 0)?;
                if let Some(written) = path.as_str() {
                    // Path data only: the letters of the path grammar, numbers and separators.
                    ensure!(
                        written.chars().all(|c| c.is_ascii_digit()
                            || " ,.-+eEMmZzLlHhVvCcSsQqTtAa".contains(c)),
                        "`svgPath` is SVG path data"
                    );
                }
                json!({ "svgPath": path })
            }
            _ => dynamic(value, Want::Text, 40, 0)?,
        },
        P::Url => match value {
            Value::String(named) => files(named).with_context(|| {
                format!(
                    "`{named}` is not a picture, video or sound file inside the project folder or the temporary directory; a web address is never loaded"
                )
            })?,
            _ => bail!(
                "is the literal path of a file in the project folder, never a binding or an address"
            ),
        },
        P::Steps => match value {
            Value::Array(items) => {
                ensure!(items.len() <= MAX_LIST, "more than {MAX_LIST} steps");
                let mut kept = Vec::new();
                for item in items {
                    let state = item["state"].as_str().unwrap_or("todo");
                    ensure!(
                        ["done", "active", "todo", "failed"].contains(&state),
                        "a step's `state` is done, active, todo or failed"
                    );
                    kept.push(json!({
                        "text": dynamic(&item["text"], Want::Text, MAX_TEXT, 0)
                            .context("every step needs `text`")?,
                        "state": state,
                    }));
                }
                kept.into()
            }
            _ => dynamic(value, Want::Any, MAX_TEXT, 0)?,
        },
        P::Cells => {
            let cells = value.as_array().context("is a list of column names")?;
            ensure!(!cells.is_empty() && cells.len() <= 8, "is 1 to 8 columns");
            cells
                .iter()
                .map(|cell| dynamic(cell, Want::Scalar, 400, 0))
                .collect::<Result<Vec<_>>>()?
                .into()
        }
        P::Rows => match value {
            Value::Array(rows) => {
                ensure!(rows.len() <= 100, "more than 100 rows");
                let mut kept = Vec::new();
                for row in rows {
                    let cells = row.as_array().context("every row is a list of cells")?;
                    ensure!(cells.len() <= 8, "a row has more than 8 cells");
                    kept.push(Value::from(
                        cells
                            .iter()
                            .map(|cell| dynamic(cell, Want::Scalar, 400, 0))
                            .collect::<Result<Vec<_>>>()?,
                    ));
                }
                kept.into()
            }
            _ => dynamic(value, Want::Any, MAX_TEXT, 0)?,
        },
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Want {
    Text,
    Number,
    Flag,
    Strings,
    Scalar,
    Any,
}

/// A dynamic value: a literal of the wanted kind, a binding, or a function of the catalog.
fn dynamic(value: &Value, want: Want, cap: usize, depth: usize) -> Result<Value> {
    ensure!(
        depth < MAX_NEST,
        "RECURSION_LIMIT_EXCEEDED: nested deeper than {MAX_NEST}"
    );
    if let Value::Object(map) = value {
        if map.contains_key("@path") {
            let path = value["@path"]
                .as_str()
                .context("`@path` is a JSON Pointer")?;
            return Ok(json!({"@path": pointer(path)?}));
        }
        if map.contains_key("@call") {
            return function(value, depth);
        }
    }
    Ok(match (want, value) {
        (Want::Text | Want::Scalar, Value::String(text)) => clip(text, cap).into(),
        (Want::Scalar, Value::Number(_) | Value::Bool(_)) => value.clone(),
        (Want::Scalar, Value::Null) => "".into(),
        (Want::Number, Value::Number(_)) | (Want::Flag, Value::Bool(_)) => value.clone(),
        (Want::Strings, Value::Array(items)) => {
            ensure!(items.len() <= MAX_LIST, "more than {MAX_LIST} values");
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map(|text| Value::from(clip(text, cap)))
                        .context("is a list of strings")
                })
                .collect::<Result<Vec<_>>>()?
                .into()
        }
        (Want::Any, Value::String(text)) => clip(text, cap.max(MAX_LABEL)).into(),
        (Want::Any, Value::Array(items)) => {
            ensure!(items.len() <= 100, "more than 100 values");
            items
                .iter()
                .map(|item| dynamic(item, Want::Any, cap, depth + 1))
                .collect::<Result<Vec<_>>>()?
                .into()
        }
        (Want::Any, Value::Object(map)) => {
            ensure!(map.len() <= MAX_LIST, "more than {MAX_LIST} keys");
            let mut kept = Map::new();
            for (key, one) in map {
                ensure!(
                    !key.starts_with('@'),
                    "INVALID_RESERVED_KEY: `{key}` is not a key a value may carry"
                );
                kept.insert(clip(key, MAX_ID), dynamic(one, Want::Any, cap, depth + 1)?);
            }
            Value::Object(kept)
        }
        (Want::Any, other) => other.clone(),
        (Want::Text, _) => bail!("VALIDATION_FAILED: is a string, a binding or a function"),
        (Want::Number, _) => bail!("VALIDATION_FAILED: is a number, a binding or a function"),
        (Want::Flag, _) => bail!("VALIDATION_FAILED: is true or false, a binding or a function"),
        (Want::Strings, _) => {
            bail!("VALIDATION_FAILED: is a list of strings, a binding or a function")
        }
        (Want::Scalar, _) => bail!("VALIDATION_FAILED: is a string or a number"),
    })
}

fn function(value: &Value, depth: usize) -> Result<Value> {
    let name = value["@call"].as_str().unwrap_or_default();
    ensure!(
        name != "openUrl",
        "INVALID_FUNCTION_CALL: openUrl is only a Button's action"
    );
    ensure!(
        FUNCTIONS.contains(&name),
        "UNKNOWN_FUNCTION: `{name}` is not a function; the catalog has {}",
        FUNCTIONS.join(", ")
    );
    let mut args = Map::new();
    if let Some(asked) = value.get("args").filter(|args| !args.is_null()) {
        let asked = asked.as_object().context("`args` is an object")?;
        ensure!(asked.len() <= 12, "more than 12 arguments");
        for (key, one) in asked {
            let cleaned = if name == "regex" && key == "pattern" {
                let pattern = one.as_str().context("`pattern` is a literal string")?;
                safe_pattern(pattern)?;
                pattern.into()
            } else {
                dynamic(one, Want::Any, MAX_TEXT, depth + 1)
                    .with_context(|| format!("{name}: `{key}`"))?
            };
            args.insert(clip(key, 40), cleaned);
        }
    }
    Ok(json!({"@call": name, "args": args}))
}

/// A2UI's regex dialect, and one rule of Orochi's: no repeated group that itself repeats or
/// chooses. The pattern runs in the window and on the phone against what the person types,
/// and a pattern an agent was talked into writing must not be able to hang either.
fn safe_pattern(pattern: &str) -> Result<()> {
    ensure!(
        pattern.chars().count() <= 256,
        "a pattern is at most 256 characters"
    );
    ensure!(
        !pattern.contains("(?<") && !pattern.contains("\\p{") && !pattern.contains("\\P{"),
        "lookbehind, named groups and \\p{{…}} are not in A2UI's regex dialect"
    );
    let chars: Vec<char> = pattern.chars().collect();
    // Each open group: whether something inside it repeats or chooses.
    let mut open: Vec<bool> = Vec::new();
    let mut class = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            ensure!(
                !('1'..='9').contains(&next) && next != 'k',
                "backreferences are not in A2UI's regex dialect"
            );
            i += 2;
            continue;
        }
        if class {
            class = c != ']';
        } else {
            match c {
                '[' => class = true,
                '(' => open.push(false),
                '|' | '*' | '+' | '{' => {
                    if let Some(inside) = open.last_mut() {
                        *inside = true;
                    }
                }
                ')' => {
                    let inside = open.pop().unwrap_or(false);
                    let repeated = matches!(chars.get(i + 1), Some('*' | '+' | '{'));
                    ensure!(
                        !(inside && repeated),
                        "a repeated group may not itself repeat or choose (`(a+)+`, `(a|b)*`): write it without the nesting"
                    );
                    if inside && let Some(outer) = open.last_mut() {
                        *outer = true;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    Ok(())
}

/// The two things a press may do, and nothing else.
fn action(asked: &Value) -> Result<Value> {
    if let Some(event) = asked.get("event") {
        let name = event["name"]
            .as_str()
            .context("INVALID_ACTION: an event needs a `name`")?;
        ensure!(
            !name.is_empty() && name.len() <= MAX_ID && !name.chars().any(char::is_control),
            "INVALID_ACTION: an event's `name` is 1-{MAX_ID} characters"
        );
        let mut out = Map::new();
        out.insert("name".into(), name.into());
        if let Some(said) = event.get("userMessage").filter(|value| !value.is_null()) {
            out.insert(
                "userMessage".into(),
                dynamic(said, Want::Text, MAX_TEXT, 0)?,
            );
        }
        if let Some(context) = event.get("context").filter(|value| !value.is_null()) {
            let context = context.as_object().context("`context` is an object")?;
            ensure!(context.len() <= 20, "more than 20 keys in `context`");
            let mut kept = Map::new();
            for (key, value) in context {
                kept.insert(clip(key, MAX_ID), dynamic(value, Want::Any, MAX_TEXT, 0)?);
            }
            out.insert("context".into(), kept.into());
        }
        return Ok(json!({ "event": out }));
    }
    if let Some(call) = asked.get("functionCall") {
        ensure!(
            call["@call"].as_str() == Some("openUrl"),
            "INVALID_ACTION: the one function an action may call here is openUrl"
        );
        let url = match &call["args"]["url"] {
            Value::String(target) => {
                ensure!(
                    place(target),
                    "INVALID_ACTION: openUrl opens orochi://thread/<id> or orochi://project/<id>, and nothing else"
                );
                target.as_str().into()
            }
            other => dynamic(other, Want::Text, MAX_LABEL, 0)
                .context("INVALID_ACTION: openUrl needs `url`")?,
        };
        return Ok(json!({"functionCall": {"@call": "openUrl", "args": {"url": url}}}));
    }
    bail!(
        "INVALID_ACTION: an action is {{\"event\": {{\"name\": …}}}} or {{\"functionCall\": {{\"@call\": \"openUrl\", …}}}}"
    )
}

/// A conversation or a project in the app, as the clients' own link reader takes it.
fn place(target: &str) -> bool {
    let Some(rest) = target.strip_prefix("orochi://") else {
        return false;
    };
    let Some((kind, id)) = rest.split_once('/') else {
        return false;
    };
    matches!(kind, "thread" | "project")
        && !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A JSON Pointer, absolute or (inside a template) relative to the item.
fn pointer(path: &str) -> Result<String> {
    ensure!(
        path.len() <= MAX_LABEL && !path.chars().any(char::is_control),
        "a path is a JSON Pointer such as /user/name"
    );
    Ok(path.to_owned())
}

fn clip(text: &str, cap: usize) -> String {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    if clean.chars().count() <= cap {
        return clean;
    }
    let mut kept: String = clean.chars().take(cap.saturating_sub(1)).collect();
    kept.push('…');
    kept
}

/// The messages a tool result carries under `MARK`, however the agent's adapter wrapped the
/// text. They are what `apply` wrote, and `settle` checks each again: a result is text some
/// program wrote, not proof of having passed.
pub fn in_result(output: Option<&str>, raw: Option<&Value>) -> Vec<Value> {
    let mut texts = Vec::new();
    if let Some(output) = output {
        texts.push(output.to_owned());
    }
    fn strings(value: &Value, out: &mut Vec<String>, depth: usize) {
        match value {
            Value::String(text) if text.contains(MARK) => out.push(text.clone()),
            Value::Array(items) if depth < 6 => {
                items.iter().for_each(|v| strings(v, out, depth + 1));
            }
            Value::Object(map) if depth < 6 => {
                if let Some(found) = map.get(MARK) {
                    out.push(json!({ MARK: found }).to_string());
                }
                map.values().for_each(|v| strings(v, out, depth + 1));
            }
            _ => {}
        }
    }
    if let Some(raw) = raw {
        strings(raw, &mut texts, 0);
    }
    let needle = format!("{{\"{MARK}\"");
    texts
        .iter()
        .find_map(|text| {
            let at = text.find(&needle)?;
            let value = serde_json::Deserializer::from_str(&text[at..])
                .into_iter::<Value>()
                .next()?
                .ok()?;
            value[MARK].as_array().cloned()
        })
        .unwrap_or_default()
}

/// One message of a tool result as the row that is stored and drawn: a surface whole
/// (`surfaceId`, `catalogId`, `sendDataModel`, `components`, `dataModel`), or
/// `{surfaceId, deleted}` for a deletion. `files` turns a media path into what was kept of it.
pub fn settle(message: &Value, files: &mut Files) -> Result<Value> {
    if let Some(gone) = message.get("deleteSurface") {
        return Ok(json!({"surfaceId": surface_id(gone)?, "deleted": true}));
    }
    ensure!(
        message.get("createSurface").is_some(),
        "not a surface as Orochi wrote it"
    );
    let mut fresh = Surfaces::default();
    let mut result = fresh.apply(&json!([message]), files)?;
    result[MARK]
        .get_mut(0)
        .map(|message| message["createSurface"].take())
        .filter(Value::is_object)
        .context("the surface has no `root`")
}

/// What a stored surface says, as text: what a search finds and a terminal shows of it.
pub fn plain(stored: &Value) -> String {
    let Some(listed) = stored["components"].as_array() else {
        return String::new();
    };
    let by_id: BTreeMap<&str, &Value> = listed
        .iter()
        .filter_map(|component| Some((component["id"].as_str()?, component)))
        .collect();
    fn said(value: &Value) -> Option<&str> {
        value.as_str().filter(|text| !text.trim().is_empty())
    }
    fn cells(row: &Value) -> String {
        row.as_array()
            .into_iter()
            .flatten()
            .map(|cell| match cell {
                Value::String(text) => text.clone(),
                Value::Object(_) | Value::Null => String::new(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" | ")
    }
    fn walk<'a>(
        id: &'a str,
        by_id: &BTreeMap<&'a str, &'a Value>,
        seen: &mut BTreeSet<&'a str>,
        out: &mut Vec<String>,
    ) {
        let Some(component) = by_id.get(id).copied() else {
            return;
        };
        if !seen.insert(id) {
            return;
        }
        match component["component"].as_str().unwrap_or_default() {
            "Stat" => out.push(format!(
                "{}: {}",
                said(&component["label"]).unwrap_or_default(),
                cells(&json!([component["value"]]))
            )),
            "Steps" => {
                for item in component["items"].as_array().into_iter().flatten() {
                    out.extend(said(&item["text"]).map(|text| format!("- {text}")));
                }
            }
            "Table" => {
                out.push(cells(&component["columns"]));
                for row in component["rows"].as_array().into_iter().flatten() {
                    out.push(cells(row));
                }
            }
            _ => {
                for key in ["text", "label", "description"] {
                    out.extend(said(&component[key]).map(str::to_owned));
                }
            }
        }
        for tab in component["tabs"].as_array().into_iter().flatten() {
            out.extend(said(&tab["title"]).map(str::to_owned));
        }
        for child in below(component) {
            walk(child, by_id, seen, out);
        }
    }
    let mut out = Vec::new();
    walk("root", &by_id, &mut BTreeSet::new(), &mut out);
    clip(&out.join("\n"), MAX_TEXT)
}
