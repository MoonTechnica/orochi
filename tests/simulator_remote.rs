//! A paired phone and the simulators: what the page offers, that looking needs nothing and
//! touching needs control taken first, that a person's touch holds off an agent's, and what
//! reaches the helper. The broker is not involved; `fake_xcrun.py` and `fake_serve_sim.py`
//! stand in for Xcode and serve-sim. The environment is process-wide, so it is one test.
#![cfg(unix)]
use orochi::{
    browser::{
        broker::Request,
        remote::{Dispatch, Remote, Reply},
    },
    config::RemoteConfig,
};
use serde_json::{Value, json};
use std::{net::SocketAddr, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const UDID: &str = "AAAAAAAA-0000-0000-0000-000000000001";

struct Nothing;
impl Dispatch for Nothing {
    fn call(&self, _: Request) -> Reply {
        Box::pin(async { json!({"content": [{"type": "text", "text": "{}"}], "isError": false}) })
    }
}

struct Answer {
    status: u16,
    headers: String,
    body: String,
}

async fn http(
    address: SocketAddr,
    method: &str,
    path: &str,
    extra: &[(&str, &str)],
    body: &str,
) -> Answer {
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in extra {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut bytes)).await;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    Answer {
        status: head
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        headers: head.to_owned(),
        body: body.to_owned(),
    }
}

async fn redeem(address: SocketAddr, code: &str) -> Answer {
    let origin = format!("http://{address}");
    http(
        address,
        "POST",
        "/pair",
        &[
            ("Origin", &origin),
            ("Content-Type", "application/json"),
            ("User-Agent", "Mozilla/5.0 (iPhone)"),
        ],
        &json!({"code": code}).to_string(),
    )
    .await
}

fn cookie_of(answer: &Answer) -> String {
    answer
        .headers
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|c| c.split(';').next())
        .expect("a cookie")
        .to_owned()
}

enum Message {
    Text(Value),
    Binary(Vec<u8>),
    Closed,
}

struct Ws {
    stream: TcpStream,
    next: u64,
}

async fn upgrade(
    address: SocketAddr,
    cookie: Option<&str>,
    origin: Option<&str>,
) -> Result<Ws, Answer> {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let mut request = format!(
        "GET /ws HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n"
    );
    if let Some(cookie) = cookie {
        request.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(origin) = origin {
        request.push_str(&format!("Origin: {origin}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await.unwrap_or(0) == 0 {
            break;
        }
        head.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let status = text
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status != 101 {
        let mut rest = String::new();
        let _ =
            tokio::time::timeout(Duration::from_secs(1), stream.read_to_string(&mut rest)).await;
        return Err(Answer {
            status,
            headers: text,
            body: rest,
        });
    }
    // RFC 6455 §1.3's own example.
    assert!(
        text.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
        "{text}"
    );
    Ok(Ws { stream, next: 1 })
}

impl Ws {
    async fn send(&mut self, value: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        let mut value = value;
        value["id"] = json!(id);
        self.send_raw(value.to_string().as_bytes()).await;
        id
    }

    async fn send_raw(&mut self, payload: &[u8]) {
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let mut out = vec![0x81u8];
        match payload.len() {
            n if n < 126 => out.push(0x80 | n as u8),
            n => {
                out.push(0x80 | 126);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
        }
        out.extend_from_slice(&mask);
        out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&out).await.unwrap();
    }

    async fn recv(&mut self) -> Message {
        loop {
            let mut head = [0u8; 2];
            match tokio::time::timeout(Duration::from_secs(5), self.stream.read_exact(&mut head))
                .await
            {
                Ok(Ok(_)) => {}
                _ => return Message::Closed,
            }
            let opcode = head[0] & 0x0f;
            let length = match head[1] & 0x7f {
                126 => {
                    let mut b = [0u8; 2];
                    self.stream.read_exact(&mut b).await.unwrap();
                    usize::from(u16::from_be_bytes(b))
                }
                127 => {
                    let mut b = [0u8; 8];
                    self.stream.read_exact(&mut b).await.unwrap();
                    u64::from_be_bytes(b) as usize
                }
                n => usize::from(n),
            };
            let mut payload = vec![0u8; length];
            self.stream.read_exact(&mut payload).await.unwrap();
            match opcode {
                0x1 => return Message::Text(serde_json::from_slice(&payload).unwrap()),
                0x2 => return Message::Binary(payload),
                0x8 => return Message::Closed,
                _ => {}
            }
        }
    }

    /// A call and its answer, as the text JSON the phone's page would read.
    async fn call(&mut self, tool: &str, scope: Option<&str>, args: Value) -> Value {
        let mut message = json!({"tool": tool, "args": args});
        if let Some(scope) = scope {
            message["scope"] = json!(scope);
        }
        let id = self.send(message).await;
        match self.recv().await {
            Message::Text(value) => {
                assert_eq!(value["id"], json!(id));
                value
            }
            Message::Binary(bytes) => {
                let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
                let mut value: Value = serde_json::from_slice(&bytes[4..4 + length]).unwrap();
                value["jpeg_len"] = json!(bytes.len() - 4 - length);
                value["jpeg"] = json!(String::from_utf8_lossy(&bytes[4 + length..]));
                value["jpeg_len"] = json!(bytes.len() - 4 - length);
                if let Some(path) = std::env::var_os("OROCHI_REAL_FRAME") {
                    std::fs::write(path, &bytes[4 + length..]).unwrap();
                }
                value
            }
            Message::Closed => panic!("the socket closed"),
        }
    }
}

fn error_of(value: &Value) -> String {
    value["error"].as_str().unwrap_or_default().to_owned()
}

fn serve_log(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("serve.log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn touches(dir: &Path) -> Vec<Value> {
    serve_log(dir)
        .into_iter()
        .filter_map(|e| e.get("msg").cloned())
        .collect()
}

#[tokio::test]
async fn a_phone_looks_freely_touches_only_with_control_and_holds_agents_off() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: the only test in this binary, so nothing else reads the environment meanwhile.
    unsafe {
        std::env::set_var(
            "OROCHI_XCRUN",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_xcrun.py"),
        );
        std::env::set_var(
            "OROCHI_SERVE_SIM",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_serve_sim.py"),
        );
        std::env::set_var("FAKE_SIM_DIR", dir.path());
    }
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let remote = Remote::start(
        &data,
        &RemoteConfig {
            enabled: true,
            ..RemoteConfig::default()
        },
        Arc::new(Nothing),
        Arc::new(|| {}),
    )
    .await
    .unwrap();
    let address = remote.address();

    let unpaired = http(address, "GET", "/simulator", &[], "").await;
    assert!(
        unpaired.body.contains("Pair this phone"),
        "not served unpaired"
    );

    let code = remote.pair().unwrap().code;
    let paired = redeem(address, &code).await;
    let cookie = cookie_of(&paired);
    let page = http(address, "GET", "/simulator", &[("Cookie", &cookie)], "").await;
    assert_eq!(page.status, 200);
    assert!(page.body.contains("Orochi simulator"));

    let origin = format!("http://{address}");
    let mut ws = upgrade(address, Some(&cookie), Some(&origin))
        .await
        .ok()
        .unwrap();

    // Looking: the booted simulator is listed, and pictures arrive, each newer than the last.
    let list = ws.call("simulator_list", None, json!({})).await;
    let sims = list["ok"]["simulators"].as_array().unwrap();
    assert_eq!(sims.len(), 1, "{list}");
    assert_eq!(sims[0]["udid"], UDID);
    let first = ws
        .call("simulator_frame", None, json!({"device": UDID, "since": 0}))
        .await;
    assert!(
        first["jpeg"].as_str().unwrap().starts_with("\u{ff}\u{fd}")
            || first["jpeg"].as_str().unwrap().contains("picture"),
        "{first}"
    );
    let seq = first["ok"]["seq"].as_u64().unwrap();
    let second = ws
        .call(
            "simulator_frame",
            None,
            json!({"device": UDID, "since": seq}),
        )
        .await;
    assert!(second["ok"]["seq"].as_u64().unwrap() > seq);

    // A name that is not a device is refused before anything is run.
    let bad = ws
        .call("simulator_frame", None, json!({"device": "../../etc"}))
        .await;
    assert!(error_of(&bad).contains("name a simulator"), "{bad}");
    let other = ws
        .call("simulator_tap", None, json!({"device": UDID}))
        .await;
    assert!(error_of(&other).contains("not available"), "{other}");

    // Touching needs control first, and nothing reached the helper until it was taken.
    let early = ws
        .call(
            "simulator_touch",
            None,
            json!({"device": UDID, "phase": "begin", "x": 0.5, "y": 0.5}),
        )
        .await;
    assert!(error_of(&early).contains("take control first"), "{early}");
    assert!(touches(dir.path()).is_empty());

    let taken = ws
        .call(
            "simulator_control",
            None,
            json!({"device": UDID, "on": true}),
        )
        .await;
    assert_eq!(taken["ok"]["control"], true, "{taken}");
    for (phase, x) in [("begin", 0.25), ("move", 0.5), ("end", 0.75)] {
        let sent = ws
            .call(
                "simulator_touch",
                None,
                json!({"device": UDID, "phase": phase, "x": x, "y": 2.0}),
            )
            .await;
        assert!(sent.get("error").is_none(), "{sent}");
    }
    let mut seen = Vec::new();
    for _ in 0..40 {
        seen = touches(dir.path());
        if seen.len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        seen.iter()
            .map(|m| m["type"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["begin", "move", "end"]
    );
    assert_eq!(seen[2]["x"], 0.75);
    assert_eq!(
        seen[0]["y"], 1.0,
        "a point past the edge is held to the screen"
    );

    let nan = ws
        .call(
            "simulator_touch",
            None,
            json!({"device": UDID, "phase": "wiggle", "x": 0.5, "y": 0.5}),
        )
        .await;
    assert!(error_of(&nan).contains("begin, move or end"), "{nan}");

    // The person's touch holds an agent off, and the list says who has the simulator.
    assert!(orochi::simulator::lease::person_driving(&data, UDID).is_some());
    let button = ws
        .call(
            "simulator_button",
            None,
            json!({"device": UDID, "name": "home"}),
        )
        .await;
    assert!(button.get("error").is_none(), "{button}");
    assert!(
        serve_log(dir.path())
            .iter()
            .any(|e| e["cli"].as_array().is_some_and(|c| c[0] == "button"))
    );
    let wrong = ws
        .call(
            "simulator_button",
            None,
            json!({"device": UDID, "name": "format"}),
        )
        .await;
    assert!(
        error_of(&wrong).contains("button must be one of"),
        "{wrong}"
    );

    // Another phone cannot touch while this one holds it.
    let second_code = remote.pair().unwrap().code;
    let second_cookie = cookie_of(&redeem(address, &second_code).await);
    let mut other_phone = upgrade(address, Some(&second_cookie), Some(&origin))
        .await
        .ok()
        .unwrap();
    let refused = other_phone
        .call(
            "simulator_control",
            None,
            json!({"device": UDID, "on": true}),
        )
        .await;
    assert!(error_of(&refused).contains("another phone"), "{refused}");
    let looking = other_phone
        .call("simulator_frame", None, json!({"device": UDID, "since": 0}))
        .await;
    assert!(
        looking.get("error").is_none(),
        "another phone may still look: {looking}"
    );

    // Giving it back frees it at once.
    let given = ws
        .call(
            "simulator_control",
            None,
            json!({"device": UDID, "on": false}),
        )
        .await;
    assert_eq!(given["ok"]["control"], false);
    assert!(orochi::simulator::lease::person_driving(&data, UDID).is_none());
    let late = ws
        .call(
            "simulator_touch",
            None,
            json!({"device": UDID, "phase": "begin", "x": 0.5, "y": 0.5}),
        )
        .await;
    assert!(error_of(&late).contains("take control first"), "{late}");
    remote.stop();
}

/// By hand, against a booted simulator and a real serve-sim:
/// `OROCHI_SERVE_SIM=…/serve-sim.js OROCHI_REAL_FRAME=/path/frame.jpg cargo test --test
/// simulator_remote -- --ignored`.
#[tokio::test]
#[ignore]
async fn real_simulator_pictures_reach_a_phone() {
    let data = tempfile::tempdir().unwrap();
    let remote = Remote::start(
        data.path(),
        &RemoteConfig {
            enabled: true,
            ..RemoteConfig::default()
        },
        Arc::new(Nothing),
        Arc::new(|| {}),
    )
    .await
    .unwrap();
    let address = remote.address();
    let cookie = cookie_of(&redeem(address, &remote.pair().unwrap().code).await);
    let origin = format!("http://{address}");
    let mut ws = upgrade(address, Some(&cookie), Some(&origin))
        .await
        .ok()
        .unwrap();
    let list = ws.call("simulator_list", None, json!({})).await;
    let udid = list["ok"]["simulators"][0]["udid"]
        .as_str()
        .expect("a booted simulator")
        .to_owned();
    let frame = ws
        .call("simulator_frame", None, json!({"device": udid, "since": 0}))
        .await;
    println!("{}", frame["ok"]);
    ws.call(
        "simulator_control",
        None,
        json!({"device": udid, "on": true}),
    )
    .await;
    for (phase, x, y) in [("begin", 0.85, 0.5), ("end", 0.85, 0.5)] {
        let sent = ws
            .call(
                "simulator_touch",
                None,
                json!({"device": udid, "phase": phase, "x": x, "y": y}),
            )
            .await;
        assert!(sent.get("error").is_none(), "{sent}");
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = ws
        .call(
            "simulator_frame",
            None,
            json!({"device": udid, "since": frame["ok"]["seq"]}),
        )
        .await;
    assert!(after.get("error").is_none(), "{after}");
    ws.call(
        "simulator_control",
        None,
        json!({"device": udid, "on": false}),
    )
    .await;
    remote.stop();
}
