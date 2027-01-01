//! A picture that pasted words link to, fetched so the message can carry it.

use anyhow::{Context, Result, bail, ensure};
use std::time::Duration;

/// A pasted page can name any address, so only what is a picture by its own bytes comes back.
const LIMIT: usize = 24 * 1024 * 1024;

pub struct Picture {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// The address a pasted picture may be fetched from: https, and nowhere on this machine.
pub fn address(url: &str) -> Result<reqwest::Url> {
    let parsed = reqwest::Url::parse(url).context("not an address")?;
    ensure!(
        parsed.scheme() == "https",
        "only https pictures are fetched"
    );
    let host = parsed.host_str().unwrap_or_default();
    ensure!(
        !host.is_empty() && host != "localhost" && !host.ends_with(".localhost"),
        "only https pictures are fetched"
    );
    Ok(parsed)
}

pub async fn picture(url: &str) -> Result<Picture> {
    let url = address(url)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || address(attempt.url().as_str()).is_err() {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()?;
    let mut answer = client.get(url).send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > LIMIT {
            bail!("the picture is too large");
        }
    }
    let sniffed = orochi::media::sniff(&bytes)
        .filter(|s| s.kind == orochi::media::Kind::Image)
        .context("not a picture")?;
    Ok(Picture {
        mime: sniffed.mime,
        bytes,
    })
}
