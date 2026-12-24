//! What the `orochi-media://` scheme answers (`docs/conversation-tabs-design.md` §4.4).
//!
//! A picture or a recording is a file beside the store, and the window asks for it by thread
//! and hash. The answer is built here, away from the webview, so it is tested without one:
//! both parts of the path are checked as plain ids, nothing else is ever opened, the type comes
//! from the file's own bytes, and a `Range` is honoured because WKWebView will not play a
//! `<video>` without partial answers.
use std::{io::Read, io::Seek, path::Path};

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

fn plain(status: u16, text: &str) -> Reply {
    Reply {
        status,
        headers: vec![("Content-Type", "text/plain; charset=utf-8".into())],
        body: text.as_bytes().to_vec(),
    }
}

/// `request` is the URL's path, `/<thread>/<sha256>`; `range` is the request's `Range` header.
pub fn serve(data: &Path, request: &str, range: Option<&str>) -> Reply {
    let mut parts = request.trim_start_matches('/').split('/');
    let (Some(thread), Some(sha), None) = (parts.next(), parts.next(), parts.next()) else {
        return plain(404, "not found");
    };
    let Some(path) = orochi::media::file(data, thread, sha) else {
        return plain(404, "not found");
    };
    let Ok(mut file) = std::fs::File::open(&path) else {
        return plain(404, "not found");
    };
    let Ok(length) = file.metadata().map(|m| m.len()) else {
        return plain(404, "not found");
    };
    let mut head = [0u8; 2048];
    let read = file.read(&mut head).unwrap_or(0);
    let Some(kind) = orochi::media::sniff(&head[..read]) else {
        return plain(404, "not found");
    };
    let headers = vec![
        ("Content-Type", kind.mime.to_string()),
        ("Accept-Ranges", "bytes".into()),
        ("X-Content-Type-Options", "nosniff".into()),
        // An SVG opened on its own may not run script; it is only ever shown through <img>.
        (
            "Content-Security-Policy",
            "default-src 'none'; sandbox".into(),
        ),
        // The name is the hash of the content, so the answer never changes.
        (
            "Cache-Control",
            "private, max-age=31536000, immutable".into(),
        ),
    ];
    ranged(file, length, headers, range)
}

/// The most one answer carries of a file in the tree, which may be a film of any length: a
/// player asks for the rest as it plays.
const CHUNK: u64 = 8 * 1024 * 1024;

/// A picture or a recording in a conversation's own folder, by its path there: what a message
/// that names one shows under itself, and what its tab plays. `files::within` holds it to the
/// folder, and anything that is not media by its own bytes is refused.
pub fn serve_tree(cwd: &Path, relative: &str, range: Option<&str>) -> Reply {
    let Ok(path) = crate::files::within(cwd, relative) else {
        return plain(404, "not found");
    };
    let Ok(mut file) = std::fs::File::open(&path) else {
        return plain(404, "not found");
    };
    let length = match file.metadata() {
        Ok(meta) if meta.is_file() => meta.len(),
        _ => return plain(404, "not found"),
    };
    let mut head = [0u8; 2048];
    let read = file.read(&mut head).unwrap_or(0);
    let Some(kind) = orochi::media::sniff(&head[..read]) else {
        return plain(404, "not found");
    };
    let headers = vec![
        ("Content-Type", kind.mime.to_string()),
        ("Accept-Ranges", "bytes".into()),
        ("X-Content-Type-Options", "nosniff".into()),
        (
            "Content-Security-Policy",
            "default-src 'none'; sandbox".into(),
        ),
        ("Cache-Control", "private, no-store".into()),
    ];
    let bounded = range
        .and_then(|r| byte_range(r, length))
        .map(|(start, end)| format!("bytes={start}-{}", end.min(start + CHUNK - 1)));
    if range.is_none() && length > 4 * CHUNK {
        return plain(413, "too large to send whole");
    }
    ranged(file, length, headers, bounded.as_deref().or(range))
}

/// Answers from an open file whole or by `Range`, adding `Content-Range`/`Content-Length` to
/// the headers given. Shared by every route that serves a file's bytes.
pub fn ranged(
    mut file: std::fs::File,
    length: u64,
    mut headers: Vec<(&'static str, String)>,
    range: Option<&str>,
) -> Reply {
    let (start, end, status) = match range.and_then(|r| byte_range(r, length)) {
        Some((start, end)) => (start, end, 206),
        None if range.is_some() => {
            headers.push(("Content-Range", format!("bytes */{length}")));
            return Reply {
                status: 416,
                headers,
                body: Vec::new(),
            };
        }
        None => (0, length.saturating_sub(1), 200),
    };
    if status == 206 {
        headers.push(("Content-Range", format!("bytes {start}-{end}/{length}")));
    }
    let mut body = vec![
        0u8;
        if length == 0 {
            0
        } else {
            (end - start + 1) as usize
        }
    ];
    if file.seek(std::io::SeekFrom::Start(start)).is_err() || file.read_exact(&mut body).is_err() {
        return plain(404, "not found");
    }
    headers.push(("Content-Length", body.len().to_string()));
    Reply {
        status,
        headers,
        body,
    }
}

pub fn plain_reply(status: u16, text: &str) -> Reply {
    plain(status, text)
}

/// `bytes=START-END`, `bytes=START-` or `bytes=-SUFFIX` for a file of `length`, as inclusive
/// offsets. Several ranges are not served; the client then gets the whole file's answer or a
/// 416, which every player copes with.
fn byte_range(header: &str, length: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || length == 0 {
        return None;
    }
    let (from, to) = spec.split_once('-')?;
    let (start, end) = match (from.trim(), to.trim()) {
        ("", suffix) => {
            let suffix: u64 = suffix.parse().ok()?;
            (length.saturating_sub(suffix.min(length)), length - 1)
        }
        (from, "") => (from.parse().ok()?, length - 1),
        (from, to) => (from.parse().ok()?, to.parse::<u64>().ok()?.min(length - 1)),
    };
    (start <= end && start < length).then_some((start, end))
}

/// Percent-decodes one part of a URL's path.
pub fn decode(part: &str) -> Option<String> {
    let mut out = Vec::with_capacity(part.len());
    let mut bytes = part.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let digit = |b: Option<u8>| (b? as char).to_digit(16);
        out.push((digit(bytes.next())? * 16 + digit(bytes.next())?) as u8);
    }
    String::from_utf8(out).ok()
}
