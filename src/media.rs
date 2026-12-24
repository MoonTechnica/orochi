//! Images, audio and video a conversation produced (`docs/conversation-tabs-design.md` §4).
//!
//! Bytes live in files, never in a row: `<data>/activity-media/<thread>/<sha256>.<ext>`,
//! `0600`, content-addressed so the same screenshot taken twice is one file. The activity
//! store keeps the index (`media`, `v_media`) and the timeline item that says where it came
//! from. Nothing here reaches telemetry, and the type of a file is read from its bytes, never
//! from what an agent said it was.
use anyhow::{Context, Result, bail};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// One file past this is not kept (its item says so).
pub const FILE_CAP: u64 = 25 * 1024 * 1024;
/// One thread's media past this drops the oldest first.
pub const THREAD_CAP: u64 = 500 * 1024 * 1024;
/// How many paths one piece of text may name before the rest are ignored.
const PATHS_PER_TEXT: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Video,
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sniffed {
    pub mime: &'static str,
    pub ext: &'static str,
    pub kind: Kind,
}

/// Where a piece of media came from: bytes an agent sent, or a file it wrote or named.
#[derive(Debug, Clone)]
pub enum Source {
    Inline(Vec<u8>),
    Path(PathBuf),
}

#[derive(Debug, Clone)]
pub struct MediaRef {
    pub name: String,
    pub source: Source,
}

/// What was kept, as the index and the timeline item record it.
#[derive(Debug, Clone, Serialize)]
pub struct Kept {
    pub sha: String,
    pub mime: String,
    pub ext: String,
    pub kind: Kind,
    pub bytes: u64,
    pub name: String,
    /// `inline` for bytes an agent sent, `path` for a file it wrote or named.
    pub source: &'static str,
    pub from: Option<String>,
    /// False when the file was too large to keep; the item still says what it was.
    pub kept: bool,
}

/// What the bytes are, or `None` for anything that is not media. HTML, PDF and archives are
/// deliberately not media: they have viewers of their own or none.
pub fn sniff(bytes: &[u8]) -> Option<Sniffed> {
    let is = |mime, ext, kind| Some(Sniffed { mime, ext, kind });
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return is("image/png", "png", Kind::Image);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return is("image/jpeg", "jpg", Kind::Image);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return is("image/gif", "gif", Kind::Image);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" {
        match &bytes[8..12] {
            b"WEBP" => return is("image/webp", "webp", Kind::Image),
            b"WAVE" => return is("audio/wav", "wav", Kind::Audio),
            _ => {}
        }
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return match &bytes[8..12] {
            b"avif" | b"avis" => is("image/avif", "avif", Kind::Image),
            b"qt  " => is("video/quicktime", "mov", Kind::Video),
            b"M4A " | b"M4B " => is("audio/mp4", "m4a", Kind::Audio),
            _ => is("video/mp4", "mp4", Kind::Video),
        };
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return is("video/webm", "webm", Kind::Video);
    }
    if bytes.starts_with(b"OggS") {
        return is("audio/ogg", "ogg", Kind::Audio);
    }
    if bytes.starts_with(b"ID3") || (bytes.len() > 2 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0)
    {
        return is("audio/mpeg", "mp3", Kind::Audio);
    }
    // SVG is text: only an image, and only when the document element is `svg`.
    let head = &bytes[..bytes.len().min(2048)];
    if let Ok(text) = std::str::from_utf8(head) {
        let text = text.trim_start_matches('\u{feff}').trim_start();
        if (text.starts_with("<svg") || text.starts_with("<?xml")) && text.contains("<svg") {
            return is("image/svg+xml", "svg", Kind::Image);
        }
    }
    None
}

const EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "mp4", "mov", "m4v", "webm", "mp3", "wav",
    "ogg", "m4a",
];

fn media_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The temporary directories an agent's files may be in. On macOS the process's own is under
/// `/var/folders`, and `/tmp` is where every tool and agent actually writes: a screenshot in
/// `/tmp` was refused as "not in the temporary directory".
pub fn temp_roots() -> Vec<PathBuf> {
    let mut roots = vec![std::env::temp_dir()];
    #[cfg(unix)]
    roots.push(PathBuf::from("/tmp"));
    roots
}

/// The one file `asked` names, for an agent handing it over: the same rule as [`find_paths`],
/// with a refusal that says which part of the rule it broke, so the agent can put it right
/// instead of trying the same path again.
pub fn shareable(asked: &str, cwd: &Path) -> Result<PathBuf> {
    if let Some(found) = find_paths(asked, cwd, &temp_roots()).into_iter().next() {
        return Ok(found);
    }
    let named = asked.trim();
    let named = named.strip_prefix("file://").unwrap_or(named);
    let path = Path::new(named);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    if !candidate.is_file() {
        bail!("{} does not exist, or is not a file", candidate.display());
    }
    if !media_extension(path) {
        bail!("{named} is not a picture, video or sound file by its name");
    }
    bail!(
        "{named} is outside the project folder ({}) and the temporary directory; copy it into \
         one of them and share that",
        cwd.display()
    )
}

/// Files a piece of text names that are worth keeping: an absolute path or one relative to
/// `cwd`, that exists, is a regular file with a media extension, and — after symlinks are
/// resolved — lies under `cwd` or one of `roots` (the temporary directory, Orochi's data). A
/// path anywhere else stays a plain word: an agent's reply must not make Orochi read `/etc`.
pub fn find_paths(text: &str, cwd: &Path, roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut within = vec![cwd.to_path_buf()];
    within.extend_from_slice(roots);
    named(text, cwd, &within, |_| true)
}

/// Pictures and recordings a command made: files its own words or its output name, written
/// since it began (`since`, milliseconds). A screenshot taken from a shell is seen this way
/// even where the command prints nothing, and a listing that names old pictures shows none. A
/// relative name is read against `cwd` and any folder the command moved to; where the file may
/// be is `roots` alone.
pub fn made_by(
    command: &str,
    output: &str,
    cwd: &Path,
    roots: &[PathBuf],
    since: i64,
) -> Vec<PathBuf> {
    let mut command = command.to_owned();
    let mut bases = vec![cwd.to_path_buf()];
    let split = |text: &str| -> Vec<String> {
        text.split(|c: char| c.is_whitespace() || ";&|()".contains(c))
            .filter(|word| !word.is_empty())
            .map(|word| word.trim_matches(['"', '\'']).to_owned())
            .collect()
    };
    // `S=/tmp/shots; tool $S/a.png`: the simplest of what a shell would fill in.
    let set: Vec<(String, String)> = split(&command)
        .iter()
        .filter_map(|word| {
            let (name, value) = word.split_once('=')?;
            let plain = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            (plain && !value.contains('$'))
                .then(|| (name.to_owned(), value.trim_matches(['"', '\'']).to_owned()))
        })
        .take(PATHS_PER_TEXT)
        .collect();
    for (name, value) in set {
        command = command.replace(&format!("${{{name}}}"), &value);
        command = command.replace(&format!("${name}/"), &format!("{value}/"));
    }
    for pair in split(&command).windows(2).filter(|pair| pair[0] == "cd") {
        if bases.len() <= PATHS_PER_TEXT {
            let from = bases.last().expect("starts with one").clone();
            bases.push(from.join(&pair[1]));
        }
    }
    let new = |path: &Path| {
        path.metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            // Some file systems keep whole seconds.
            .is_some_and(|at| at.as_millis() as i64 >= since - 1_000)
    };
    let mut found = Vec::new();
    for base in &bases {
        for text in [command.as_str(), output] {
            for path in named(text, base, roots, new) {
                if !found.contains(&path) && found.len() < PATHS_PER_TEXT {
                    found.push(path);
                }
            }
        }
    }
    found
}

/// Media files `text` names, relative ones against `base`, that lie in `roots` and pass `take`.
fn named(text: &str, base: &Path, roots: &[PathBuf], take: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect();
    let mut found: Vec<PathBuf> = Vec::new();
    let delimiters = |c: char| c.is_whitespace() || "\"'`()[]<>{}|,;=".contains(c);
    for token in text.split(delimiters) {
        let token = token.trim_end_matches(['.', ':', '!', '?']);
        let token = token.strip_prefix("file://").unwrap_or(token);
        if token.is_empty() || token.len() > 1024 {
            continue;
        }
        let path = Path::new(token);
        if !media_extension(path) {
            continue;
        }
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            base.join(path)
        };
        let Ok(real) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if !real.is_file() || !roots.iter().any(|r| real.starts_with(r)) || !take(&real) {
            continue;
        }
        if !found.contains(&real) {
            found.push(real);
        }
        if found.len() >= PATHS_PER_TEXT {
            break;
        }
    }
    found
}

pub fn store_root(data: &Path) -> PathBuf {
    data.join("activity-media")
}

pub fn thread_dir(data: &Path, thread: &str) -> PathBuf {
    store_root(data).join(thread)
}

fn valid_id(id: &str, hex: bool) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || (!hex && (c == '-' || c.is_ascii_alphanumeric())))
}

/// The stored file for a thread's media, by hash. Both parts are validated as plain ids, so
/// there is no path to walk out of the store with.
pub fn file(data: &Path, thread: &str, sha: &str) -> Option<PathBuf> {
    if !valid_id(thread, false) || sha.len() != 64 || !valid_id(sha, true) {
        return None;
    }
    let dir = thread_dir(data, thread);
    in_dir(&dir, sha).or_else(|| in_dir(&dir.join("uploads"), sha))
}

fn in_dir(dir: &Path, sha: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem == sha)
        })
}

/// The longest side of a picture sent in place of one too large to send. Models read no finer.
pub const SENT_SIDE: u32 = 3000;
/// What is taken in to be made smaller at all.
const SHRINK_CAP: u64 = 100 * 1024 * 1024;

/// A smaller copy of a picture, `side` pixels at its longest, as a JPEG kept in the
/// conversation's `small` folder (so it goes with the conversation) and made once. None where
/// the picture is no larger than that, moves (a GIF), is drawn (an SVG), or this machine has
/// nothing to do it with: macOS brings `sips`, and nothing is added for the others.
pub fn smaller(data: &Path, thread: &str, from: &Path, side: u32) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") || !valid_id(thread, false) {
        return None;
    }
    let meta = std::fs::metadata(from).ok()?;
    if !meta.is_file() || meta.len() > SHRINK_CAP {
        return None;
    }
    let mut head = Vec::new();
    use std::io::Read;
    std::fs::File::open(from)
        .ok()?
        .take(4096)
        .read_to_end(&mut head)
        .ok()?;
    let sniffed = sniff(&head)?;
    if sniffed.kind != Kind::Image || ["gif", "svg"].contains(&sniffed.ext) {
        return None;
    }
    let changed = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let key = format!("{}\n{}\n{}", from.display(), meta.len(), changed.as_nanos());
    let dir = thread_dir(data, thread).join("small");
    let name = format!("{:x}-{side}", Sha256::digest(key.as_bytes()));
    let kept = dir.join(format!("{name}.jpg"));
    if kept.is_file() {
        return Some(kept);
    }
    let sips = |args: &[&std::ffi::OsStr]| {
        std::process::Command::new("/usr/bin/sips")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())
    };
    let size = sips(
        &["-g", "pixelWidth", "-g", "pixelHeight"]
            .map(AsRef::as_ref)
            .into_iter()
            .chain([from.as_os_str()])
            .collect::<Vec<_>>(),
    )?;
    let longest = String::from_utf8_lossy(&size.stdout)
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("pixel")?
                .split_once(": ")?
                .1
                .parse::<u32>()
                .ok()
        })
        .max()?;
    // It would only be made larger, or no smaller in bytes worth having.
    if longest <= side && meta.len() <= FILE_CAP.min(8 * 1024 * 1024) {
        return None;
    }
    std::fs::create_dir_all(&dir).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for directory in [&store_root(data), &thread_dir(data, thread), &dir] {
            let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
        }
    }
    static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let partial = dir.join(format!(".{name}.{}.{made}.jpg", std::process::id()));
    let to = longest.min(side).to_string();
    let done = sips(&[
        "-s".as_ref(),
        "format".as_ref(),
        "jpeg".as_ref(),
        "-s".as_ref(),
        "formatOptions".as_ref(),
        "82".as_ref(),
        "-Z".as_ref(),
        to.as_ref(),
        from.as_os_str(),
        "--out".as_ref(),
        partial.as_os_str(),
    ]);
    let bytes = done.and_then(|_| std::fs::read(&partial).ok());
    let _ = std::fs::remove_file(&partial);
    write_private(&kept, &bytes.filter(|b| !b.is_empty())?).ok()?;
    Some(kept)
}

/// Reads what a reference holds, bounded: a path larger than the cap is not read at all.
fn read(source: &Source) -> Result<(Vec<u8>, Option<String>)> {
    match source {
        Source::Inline(bytes) => Ok((bytes.clone(), None)),
        Source::Path(path) => {
            let length = std::fs::metadata(path)?.len();
            if length > FILE_CAP {
                bail!("larger than the {FILE_CAP}-byte cap");
            }
            Ok((std::fs::read(path)?, Some(path.display().to_string())))
        }
    }
}

/// Keeps one reference: sniffs it, and writes it under its hash unless it is already there.
/// `None` means it is not media. A file over the cap comes back with `kept = false`, hashed
/// when it is inline and described only by its name when it is a path too large to read.
pub fn keep(data: &Path, thread: &str, reference: &MediaRef) -> Result<Option<Kept>> {
    keep_in(data, thread, &thread_dir(data, thread), reference)
}

/// Keeps a picture or a recording the person sent, so the conversation can show it after their
/// own file has moved. Beside what they pasted, apart from the agents' media and its cap.
pub fn keep_sent(data: &Path, thread: &str, path: &Path, name: &str) -> Result<Option<Kept>> {
    let reference = MediaRef {
        name: name.to_owned(),
        source: Source::Path(path.to_path_buf()),
    };
    keep_in(
        data,
        thread,
        &thread_dir(data, thread).join("uploads"),
        &reference,
    )
}

fn keep_in(data: &Path, thread: &str, dir: &Path, reference: &MediaRef) -> Result<Option<Kept>> {
    if !valid_id(thread, false) {
        bail!("not a thread id");
    }
    if let Source::Inline(bytes) = &reference.source
        && bytes.len() as u64 > FILE_CAP
    {
        return Ok(None);
    }
    let (bytes, from) = match read(&reference.source) {
        Ok(read) => read,
        Err(_) => return Ok(None),
    };
    let Some(sniffed) = sniff(&bytes) else {
        return Ok(None);
    };
    let sha = format!("{:x}", Sha256::digest(&bytes));
    let path = dir.join(format!("{sha}.{}", sniffed.ext));
    if !path.exists() {
        std::fs::create_dir_all(dir).context("media directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for directory in [&store_root(data), &thread_dir(data, thread), dir] {
                let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
            }
        }
        write_private(&path, &bytes)?;
    }
    Ok(Some(Kept {
        sha,
        mime: sniffed.mime.into(),
        ext: sniffed.ext.into(),
        kind: sniffed.kind,
        bytes: bytes.len() as u64,
        name: reference.name.clone(),
        source: if from.is_some() { "path" } else { "inline" },
        from,
        kept: true,
    }))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Written beside and renamed, so a reader never sees half a file.
    let partial = path.with_extension("partial");
    let mut file = options.open(&partial).or_else(|_| {
        let _ = std::fs::remove_file(&partial);
        options.open(&partial)
    })?;
    file.write_all(bytes)?;
    file.sync_all().ok();
    std::fs::rename(&partial, path)?;
    Ok(())
}

pub fn remove_file(data: &Path, thread: &str, sha: &str) {
    // Only what an agent made: the cap that asks for this never counted what the person sent.
    if valid_id(thread, false)
        && let Some(path) = in_dir(&thread_dir(data, thread), sha)
    {
        let _ = std::fs::remove_file(path);
    }
}

/// Removes every media directory whose thread is gone: what a deleted thread, a retention
/// sweep or an interrupted run left behind.
pub fn sweep(data: &Path, live: &[String]) {
    let Ok(entries) = std::fs::read_dir(store_root(data)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !live.iter().any(|id| *id == name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// `bytes` of base64 text, decoded; whitespace is ignored and padding is optional.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A content block of an ACP update (`image` or `audio`) as a reference, when it carries
/// bytes. A `uri` alone is not fetched: the agent's word is not a reason to read an address.
pub fn from_block(block: &serde_json::Value, fallback: &str) -> Option<MediaRef> {
    if !matches!(block["type"].as_str(), Some("image" | "audio")) {
        return None;
    }
    let bytes = decode_base64(block["data"].as_str()?)?;
    let name = block["uri"]
        .as_str()
        .and_then(|uri| uri.rsplit('/').next())
        .filter(|name| !name.is_empty() && name.len() <= 120 && !name.contains(['\\', ':']))
        .unwrap_or(fallback);
    Some(MediaRef {
        name: name.to_owned(),
        source: Source::Inline(bytes),
    })
}

/// The address a `resource_link` block names, which is only a name until the recorder has
/// checked where it points.
pub fn link_of(block: &serde_json::Value) -> Option<&str> {
    if block["type"].as_str() != Some("resource_link") {
        return None;
    }
    block["uri"].as_str().filter(|uri| uri.len() <= 1024)
}

/// Whether `path` is a file this module would keep as media, by its name alone.
pub fn is_media_name(path: &Path) -> bool {
    media_extension(path)
}

/// One muted line for a terminal, which does not draw pictures: `[image: shot.png · 184 KiB]`.
pub fn describe(reference: &MediaRef) -> String {
    let (bytes, what) = match &reference.source {
        Source::Inline(bytes) => (bytes.len() as u64, sniff(bytes)),
        Source::Path(path) => (
            std::fs::metadata(path).map_or(0, |m| m.len()),
            std::fs::read(path).ok().and_then(|b| sniff(&b)),
        ),
    };
    let kind = what.map_or("media", |s| match s.kind {
        Kind::Image => "image",
        Kind::Video => "video",
        Kind::Audio => "audio",
    });
    let mime = what.map_or(String::new(), |s| format!(" · {}", s.mime));
    format!(
        "[{kind}: {}{mime} · {} KiB]",
        reference.name,
        bytes.div_ceil(1024)
    )
}
