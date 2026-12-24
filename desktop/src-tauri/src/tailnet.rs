//! What Tailscale on this computer says about who is who. Read only: nothing here changes it.
//!
//! A computer signed in to Tailscale as the same person may ask to be let in without a pairing
//! link (`docs/desktop-remote-design.md`). Who a connection is from is Tailscale's answer about its
//! address, never anything the connection says about itself.
use crate::remote::in_tailnet;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    net::{IpAddr, Ipv4Addr},
    process::{Command, Stdio},
    time::Duration,
};

const PATIENCE: Duration = Duration::from_secs(8);

/// What `tailscale <args>` printed. `OROCHI_TAILSCALE` names another program, for tests.
pub(crate) fn cli(args: &[&str]) -> Option<Vec<u8>> {
    const BINARIES: &[&str] = &[
        "tailscale",
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        "/opt/homebrew/bin/tailscale",
        "/usr/local/bin/tailscale",
    ];
    let run = |binary: &str| {
        let mut command = Command::new(binary);
        command
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: no console flashes up behind the window.
            command.creation_flags(0x0800_0000);
        }
        let output = command.output().ok()?;
        output.status.success().then_some(output.stdout)
    };
    match std::env::var("OROCHI_TAILSCALE") {
        Ok(binary) => run(&binary),
        Err(_) => BINARIES.iter().find_map(|binary| run(binary)),
    }
}

async fn asked(args: Vec<String>) -> Result<Value> {
    let work = tokio::task::spawn_blocking(move || {
        cli(&args.iter().map(String::as_str).collect::<Vec<_>>())
    });
    let said = tokio::time::timeout(PATIENCE, work)
        .await
        .context("Tailscale did not answer in time")??
        .context(
            "Tailscale did not answer. Check that it is installed and signed in on this computer.",
        )?;
    serde_json::from_slice(&said).context("Tailscale's answer could not be read")
}

fn tagged(node: &Value) -> bool {
    node["Tags"].as_array().is_some_and(|tags| !tags.is_empty())
}

/// Whose this computer is. A tagged one belongs to nobody, so nothing can be the same person's.
fn owner(status: &Value) -> Option<i64> {
    let me = &status["Self"];
    let id = me["UserID"].as_i64().filter(|id| *id != 0)?;
    (status["BackendState"] == "Running" && !tagged(me)).then_some(id)
}

/// Whether the computer `whois` describes is signed in as the person this one is. A tagged
/// computer and one shared from another tailnet are not.
pub fn same_person(status: &Value, whois: &Value) -> bool {
    let node = &whois["Node"];
    let id = whois["UserProfile"]["ID"].as_i64();
    id.is_some()
        && id == owner(status)
        && node["User"].as_i64() == id
        && node["Sharer"].as_i64().unwrap_or(0) == 0
        && !tagged(node)
}

/// Whether a connection from `ip` is the same person's.
pub(crate) async fn is_mine(ip: IpAddr) -> Result<bool> {
    let args = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let (status, whois) = tokio::try_join!(
        asked(args(&["status", "--json", "--peers=false"])),
        asked(args(&["whois", "--json", &ip.to_string()])),
    )?;
    Ok(same_person(&status, &whois))
}

/// One of the person's other computers.
#[derive(Debug, Clone, PartialEq)]
pub struct Mate {
    pub name: String,
    pub ip: Ipv4Addr,
}

/// The person's other computers that are on now, by Tailscale's own list. Phones are not here.
pub fn mates_in(status: &Value) -> Vec<Mate> {
    let Some(me) = owner(status) else {
        return Vec::new();
    };
    let mut mates: Vec<Mate> = status["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|peers| peers.values())
        .filter(|peer| {
            peer["UserID"].as_i64() == Some(me)
                && peer["Online"] == true
                && peer["ShareeNode"] != true
                && !tagged(peer)
                && matches!(peer["OS"].as_str(), Some("macOS" | "windows" | "linux"))
        })
        .filter_map(|peer| {
            let ip = peer["TailscaleIPs"].as_array()?.iter().find_map(|ip| {
                let ip = ip.as_str()?.parse::<Ipv4Addr>().ok()?;
                (in_tailnet(ip) || crate::peers::allowed(ip.into())).then_some(ip)
            })?;
            let name: String = peer["HostName"].as_str()?.chars().take(64).collect();
            Some(Mate { name, ip })
        })
        .collect();
    mates.sort_by(|a, b| (&a.name, a.ip).cmp(&(&b.name, b.ip)));
    mates
}

pub(crate) async fn mates() -> Result<Vec<Mate>> {
    let status = asked(vec!["status".into(), "--json".into()]).await?;
    if owner(&status).is_none() {
        bail!("Tailscale on this computer is not signed in as a person");
    }
    Ok(mates_in(&status))
}
