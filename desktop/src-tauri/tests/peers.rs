//! One desktop opening another (`docs/desktop-remote-design.md`): the client in `peers.rs`
//! against the real server in `remote.rs`, over loopback in place of the tailnet.
use orochi::media::{MediaRef, Source};
use orochi_desktop::{
    peers::{Changes, NEEDS_PAIRING, NOT_REMOTE, Peers},
    remote::Remote,
    view::Client,
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

struct There {
    dir: tempfile::TempDir,
    data: PathBuf,
    thread: String,
    remote: Remote,
}

async fn there() -> There {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: set once, before anything in this process reads it.
    ONCE.call_once(|| unsafe { std::env::set_var("OROCHI_REMOTE_BIND", "127.0.0.1:0") });
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("there");
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let client = Client::open(&data)
        .unwrap()
        .with_config(&data.join("config.toml"));
    let thread = client.new_thread(&repo, false, None).unwrap();
    let remote = Remote::new(&data, Arc::new(Mutex::new(client)), "orochi".into());
    remote.enable().await.unwrap();
    There {
        dir,
        data,
        thread,
        remote,
    }
}

impl There {
    fn here(&self) -> (PathBuf, Peers) {
        let data = self.dir.path().join("here");
        let peers = Peers::new(&data);
        (data, peers)
    }
}

async fn until(peers: &Peers, key: &str, wanted: impl Fn(&Changes) -> bool) -> Changes {
    for _ in 0..200 {
        let changes = peers.changed("main", key).unwrap();
        if wanted(&changes) {
            return changes;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it never came");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paired_desktop_reads_sends_and_hears_what_changed() {
    let there = there().await;
    let (data, here) = there.here();
    let peer = here.add(&there.remote.pair().unwrap().url).await.unwrap();
    assert_eq!(here.list().unwrap(), vec![peer.clone()]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let kept = std::fs::metadata(data.join("remote/peers.json")).unwrap();
        assert_eq!(kept.permissions().mode() & 0o777, 0o600);
    }
    let _ = data;

    let sidebar = here
        .call(&peer.key, "sidebar", &json!({ "limit": 30 }))
        .await
        .unwrap();
    assert_eq!(sidebar[0]["threads"][0]["id"], there.thread.as_str());

    until(&here, &peer.key, |c| c.connected && c.all).await;
    // A file of this computer, and a message that carries it.
    let shot = there.dir.path().join("note.txt");
    std::fs::write(&shot, "from here").unwrap();
    let kept = here.upload(&peer.key, &there.thread, &shot).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(kept.as_str().unwrap()).unwrap(),
        "from here"
    );
    here.call(
        &peer.key,
        "send",
        &json!({ "thread": there.thread, "text": "hello from the other desk", "files": [kept] }),
    )
    .await
    .unwrap();
    until(&here, &peer.key, |c| c.threads.contains(&there.thread)).await;
    // Long enough to come back packed, and read whole.
    let long = "words ".repeat(2_000);
    here.call(
        &peer.key,
        "send",
        &json!({ "thread": there.thread, "text": long }),
    )
    .await
    .unwrap();
    let thread = here
        .call(&peer.key, "thread", &json!({ "id": there.thread }))
        .await
        .unwrap()
        .to_string();
    assert!(thread.contains("hello from the other desk"));
    assert!(thread.contains(long.trim()));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_the_computers_own_is_refused_here_and_a_revoked_desktop_is_told_so() {
    let there = there().await;
    let (_, here) = there.here();
    let peer = here.add(&there.remote.pair().unwrap().url).await.unwrap();
    for command in ["save_settings", "delete_project", "term_open", "../me"] {
        let error = here.call(&peer.key, command, &json!({})).await.unwrap_err();
        assert_eq!(error.to_string(), NOT_REMOTE, "{command}");
    }
    until(&here, &peer.key, |c| c.connected).await;
    // Pairing again replaces the row on both sides.
    let again = here.add(&there.remote.pair().unwrap().url).await.unwrap();
    assert_eq!(again.key, peer.key);
    assert_eq!(here.list().unwrap().len(), 1);
    assert_eq!(there.remote.devices().len(), 1);

    there.remote.revoke(&there.remote.devices()[0].id).unwrap();
    let error = here
        .call(&peer.key, "sidebar", &json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), NEEDS_PAIRING);
    let told = until(&here, &peer.key, |c| c.error.is_some()).await;
    assert!(!told.connected);
    assert!(here.remove(&peer.key).await.unwrap());
    assert!(here.list().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_computer_signs_this_one_out_there() {
    let there = there().await;
    let (_, here) = there.here();
    let peer = here.add(&there.remote.pair().unwrap().url).await.unwrap();
    assert!(here.remove(&peer.key).await.unwrap());
    assert!(there.remote.devices().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_outside_the_tailnet_to_itself_or_used_twice_is_refused() {
    let there = there().await;
    let (_, here) = there.here();
    for (link, why) in [
        ("https://example.com", "not a pairing link"),
        (
            "orochi://pair?host=192.168.1.4&port=47821&code=1",
            "tailnet",
        ),
        ("orochi://pair?host=8.8.8.8&port=47821&code=1", "tailnet"),
        (
            "orochi://pair?host=studio.local&port=47821&code=1",
            "address",
        ),
        ("orochi://pair?host=100.64.0.7&port=0&code=1", "port"),
    ] {
        let error = here.add(link).await.unwrap_err().to_string();
        assert!(error.contains(why), "{link}: {error}");
    }
    let link = there.remote.pair().unwrap().url;
    let own = Peers::new(&there.data).add(&link).await.unwrap_err();
    assert!(own.to_string().contains("this computer's own"), "{own}");
    here.add(&link).await.unwrap();
    let twice = here.add(&link).await.unwrap_err().to_string();
    assert!(twice.contains("already used"), "{twice}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_is_fetched_with_its_range_and_nothing_else_is() {
    let there = there().await;
    let (_, here) = there.here();
    let peer = here.add(&there.remote.pair().unwrap().url).await.unwrap();
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0123456789abcdefghij";
    let sha = orochi::media::keep(
        &there.data,
        &there.thread,
        &MediaRef {
            source: Source::Inline(PNG.to_vec()),
            name: "shot.png".into(),
        },
    )
    .unwrap()
    .unwrap()
    .sha;
    let path = format!("/peer/{}/{}/{sha}", peer.key, there.thread);
    let whole = here.media(&path, None).await;
    assert_eq!((whole.status, whole.body.as_slice()), (200, PNG));
    let part = here.media(&path, Some("bytes=0-3")).await;
    assert_eq!((part.status, part.body.as_slice()), (206, &PNG[..4]));
    // A picture a reply names by its path, from that conversation's folder and nowhere else.
    let cwd = orochi_desktop::view::Client::open(&there.data)
        .unwrap()
        .cwd(&there.thread)
        .unwrap();
    std::fs::write(cwd.join("a shot.png"), PNG).unwrap();
    let tree = |file: &str| format!("/peer/{}/tree/{}/{file}", peer.key, there.thread);
    let named = here.media(&tree("a%20shot.png"), None).await;
    assert_eq!((named.status, named.body.as_slice()), (200, PNG));
    for out in ["..%2Fsecret.png", "%2Fetc%2Fhosts", "gone.png", "%zz"] {
        let refused = here.media(&tree(out), None).await.status;
        assert!((400..500).contains(&refused), "{out}: {refused}");
    }
    for bad in ["/peer/x/y/z", "/peer//", "/peer/a/../b", "/x/y"] {
        assert_eq!(here.media(bad, None).await.status, 404, "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_windows_are_each_told_what_moved() {
    let there = there().await;
    let (_, here) = there.here();
    let peer = here.add(&there.remote.pair().unwrap().url).await.unwrap();
    // The office of the main window and that computer's own window, looking at once.
    let mut told = [false; 2];
    let look = |told: &mut [bool; 2], wanted: &dyn Fn(&Changes) -> bool| {
        for (window, told) in ["main", "peer-a"].into_iter().zip(told) {
            *told |= wanted(&here.changed(window, &peer.key).unwrap());
        }
    };
    for _ in 0..200 {
        look(&mut told, &|c| c.connected && c.all);
        if told == [true; 2] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(told, [true; 2], "each opens a link of its own");
    here.call(
        &peer.key,
        "send",
        &json!({ "thread": there.thread, "text": "hello" }),
    )
    .await
    .unwrap();
    told = [false; 2];
    for _ in 0..200 {
        look(&mut told, &|c| c.threads.contains(&there.thread));
        if told == [true; 2] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        told, [true; 2],
        "what one window heard is not taken from the other"
    );
}

#[test]
fn only_a_web_address_reaches_the_browser() {
    use orochi_desktop::view::web_address;
    assert_eq!(
        web_address("https://example.com/a b").unwrap(),
        "https://example.com/a%20b"
    );
    for refused in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "-a Calculator",
        "vscode://x",
    ] {
        assert!(web_address(refused).is_err(), "{refused}");
    }
}

/// A `tailscale` that says this computer and whoever connects are one person's.
#[cfg(unix)]
fn tailscale() {
    use std::os::unix::fs::PermissionsExt;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = Box::leak(Box::new(tempfile::tempdir().unwrap())).path();
        let program = dir.join("tailscale");
        let me = r#""BackendState":"Running","Self":{"UserID":7}"#;
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\ncase \"$1\" in\nstatus) echo '{{{me},\"Peer\":{{\"a\":{{\"UserID\":7,\"Online\":true,\"OS\":\"macOS\",\"HostName\":\"studio\",\"TailscaleIPs\":[\"127.0.0.1\"]}}}}}}';;\nwhois) echo '{{\"Node\":{{\"User\":7}},\"UserProfile\":{{\"ID\":7}}}}';;\n*) exit 1;;\nesac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: set once; only the tests that call this read it.
        unsafe { std::env::set_var("OROCHI_TAILSCALE", &program) };
    });
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_same_persons_computer_asks_and_is_let_in_once_the_person_there_approves_the_number() {
    tailscale();
    let there = there().await;
    let at = there.remote.address().unwrap();
    let here = Peers::new(&there.dir.path().join("here")).on_port(at.port());
    let state = |found: Vec<orochi_desktop::peers::Nearby>| {
        found.into_iter().map(|n| n.state).collect::<Vec<_>>()
    };
    // Off until it is turned on there, whoever asks.
    assert_eq!(state(here.nearby().await.unwrap()), ["closed"]);
    assert!(here.ask(at.ip()).await.is_err());
    assert!(there.remote.asking().is_none());

    there.remote.set_findable(true).unwrap();
    assert_eq!(state(here.nearby().await.unwrap()), ["ready"]);
    // Refused by the person there: nothing is given out.
    here.ask(at.ip()).await.unwrap();
    assert!(
        there
            .remote
            .decide(&there.remote.asking().unwrap().id, false)
    );
    assert!(
        here.answered()
            .await
            .unwrap_err()
            .to_string()
            .contains("declined")
    );
    assert!(here.list().unwrap().is_empty() && there.remote.devices().is_empty());

    // Taken back: the person there is no longer asked, and an answer to it does nothing.
    here.ask(at.ip()).await.unwrap();
    let stale = there.remote.asking().unwrap().id;
    here.give_up().await;
    assert!(there.remote.asking().is_none() && !there.remote.decide(&stale, true));

    let number = here.ask(at.ip()).await.unwrap();
    let asking = there.remote.asking().unwrap();
    assert_eq!(asking.number, number);
    assert!(number.len() == 6 && number.bytes().all(|b| b.is_ascii_digit()));
    assert!(
        !there.remote.decide(&stale, true),
        "an earlier question's answer"
    );
    assert!(here.answered().await.unwrap().is_none(), "still waiting");
    // One at a time, so the number on the screen is never swapped under the person.
    let other = Peers::new(&there.dir.path().join("other")).on_port(at.port());
    assert!(other.ask(at.ip()).await.is_err());
    assert_eq!(there.remote.asking().unwrap().id, asking.id);
    assert!(there.remote.decide(&asking.id, true));
    let peer = here.answered().await.unwrap().unwrap();
    assert!(here.nearby().await.unwrap().is_empty(), "listed already");
    here.call(
        &peer.key,
        "sidebar",
        &json!({ "limit": 30, "archived": false }),
    )
    .await
    .unwrap();
    assert!(there.remote.devices()[0].computer);

    // A page in a browser over there is not that computer asking.
    let http = reqwest::Client::new();
    for (name, value) in [
        ("origin", "https://example.com".to_owned()),
        ("sec-fetch-site", "same-origin".to_owned()),
        ("host", format!("rebound.example.com:{}", at.port())),
    ] {
        let answer = http
            .post(format!("http://{at}/join"))
            .header(name, value)
            .body(r#"{"device":"page"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 403, "{name}");
    }
    assert!(there.remote.asking().is_none());
    assert!(here.ask("100.64.0.9".parse().unwrap()).await.is_err());

    // Turned off: whoever is asking is dropped, and one already let in stays.
    other.ask(at.ip()).await.unwrap();
    let id = there.remote.asking().unwrap().id;
    there.remote.set_findable(false).unwrap();
    assert!(there.remote.asking().is_none() && !there.remote.decide(&id, true));
    assert!(other.answered().await.is_err());
    here.call(
        &peer.key,
        "sidebar",
        &json!({ "limit": 30, "archived": false }),
    )
    .await
    .unwrap();
}

#[test]
fn only_a_computer_signed_in_as_the_same_person_is_theirs() {
    use orochi_desktop::tailnet::{mates_in, same_person};
    let me = json!({ "BackendState": "Running", "Self": { "UserID": 7 } });
    let whois = |user: i64, more: serde_json::Value| {
        let mut node = json!({ "User": user });
        node.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({ "Node": node, "UserProfile": { "ID": user } })
    };
    assert!(same_person(&me, &whois(7, json!({}))));
    assert!(!same_person(&me, &whois(8, json!({}))), "somebody else");
    assert!(!same_person(&me, &whois(7, json!({ "Tags": ["tag:ci"] }))));
    assert!(!same_person(&me, &whois(7, json!({ "Sharer": 8 }))));
    assert!(!same_person(&me, &json!({})) && !same_person(&json!({}), &json!({})));
    let tagged = json!({ "BackendState": "Running", "Self": { "UserID": 7, "Tags": ["tag:x"] } });
    assert!(!same_person(&tagged, &whois(7, json!({}))));

    let peer = |user: i64, os: &str, online: bool, ip: &str| json!({ "UserID": user, "OS": os, "Online": online, "HostName": os, "TailscaleIPs": ["fd7a::1", ip] });
    let mut status = me.clone();
    status["Peer"] = json!({
        "a": peer(7, "macOS", true, "100.64.0.2"),
        "b": peer(7, "iOS", true, "100.64.0.3"),
        "c": peer(7, "linux", false, "100.64.0.4"),
        "d": peer(8, "macOS", true, "100.64.0.5"),
        "e": peer(7, "windows", true, "192.168.1.2"),
    });
    let found: Vec<String> = mates_in(&status).iter().map(|m| m.ip.to_string()).collect();
    assert_eq!(found, ["100.64.0.2"]);
}
