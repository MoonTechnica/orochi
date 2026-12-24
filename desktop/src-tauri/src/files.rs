//! The Files pane: the thread's working tree, read from the disk (`docs/files-pane-design.md`).
//!
//! This is the one part of the window that is not a query over the store, on purpose: the store
//! holds what was said and done, and the tree is the user's own disk. Nothing read here is ever
//! written anywhere. Every path goes through `within`, because the repository is not trusted and
//! a path can arrive from an agent's tool call.
//!
//! The pane also **edits**: `write`, `create` and `rename` change the disk, and only ever with
//! what the person typed in the window's editor — no agent is given a way to them. A save is
//! refused when the file changed on disk since it was read, so an agent's edit made meanwhile
//! is never silently overwritten.
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// What the viewer reads of one file: the cap patches already have.
pub const READ_LIMIT: u64 = 512 * 1024;
/// An image larger than this is described rather than drawn.
const IMAGE_LIMIT: u64 = 2 * 1024 * 1024;
/// Status lines kept from one `git status`; past it the header says the state is partial.
const STATUS_LIMIT: usize = 20_000;
/// Entries listed from one directory.
const LIST_LIMIT: usize = 5_000;
/// Files considered by a name search when the tree is not a repository.
const WALK_LIMIT: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Dir,
    File,
    Symlink,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Conflict,
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
}

impl Status {
    /// Which of two states a directory shows when both are under it.
    fn weight(self) -> u8 {
        match self {
            Status::Conflict => 6,
            Status::Modified => 5,
            Status::Added => 4,
            Status::Deleted => 3,
            Status::Renamed => 2,
            Status::Untracked => 1,
            Status::Ignored => 0,
        }
    }

    /// The two columns of `git status --porcelain`, as a person reads them.
    fn parse(x: u8, y: u8) -> Option<Self> {
        Some(match (x, y) {
            (b'!', b'!') => Status::Ignored,
            (b'?', b'?') => Status::Untracked,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => Status::Conflict,
            (b'R' | b'C', _) => Status::Renamed,
            (b'A', _) => Status::Added,
            (b'D', _) | (_, b'D') => Status::Deleted,
            (b'M' | b'T', _) | (_, b'M' | b'T') => Status::Modified,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub name: String,
    /// Relative to the thread's tree, `/`-separated.
    pub path: String,
    pub kind: Kind,
    pub size: Option<u64>,
    pub status: Option<Status>,
    /// A directory: the strongest state of anything under it.
    pub within: Option<Status>,
    /// Deleted in the tree but still known to git: listed so the deletion is visible, never
    /// opened.
    pub missing: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileText {
    pub path: String,
    pub bytes: u64,
    pub modified_at: i64,
    pub text: String,
    pub lines: u64,
    pub truncated: bool,
    pub binary: bool,
    pub image: Option<String>,
    pub status: Option<Status>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub path: String,
    pub line: Option<u64>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Name,
    Content,
}

impl By {
    pub fn parse(by: &str) -> Result<Self> {
        Ok(match by {
            "name" => By::Name,
            "content" => By::Content,
            other => bail!("no search by {other}"),
        })
    }
}

/// The whole tree's git state, read once and folded up to every directory.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TreeState {
    pub repository: bool,
    pub partial: bool,
    pub read_at: i64,
    #[serde(skip)]
    own: HashMap<String, Status>,
    #[serde(skip)]
    under: HashMap<String, Status>,
    #[serde(skip)]
    ignored: HashSet<String>,
}

impl TreeState {
    pub fn status(&self, path: &str) -> Option<Status> {
        if let Some(status) = self.own.get(path) {
            return Some(*status);
        }
        // Git names an ignored directory once; everything inside it is ignored with it.
        let mut at = path;
        loop {
            if self.ignored.contains(at) {
                return Some(Status::Ignored);
            }
            match at.rsplit_once('/') {
                Some((parent, _)) => at = parent,
                None => return None,
            }
        }
    }

    pub fn within(&self, path: &str) -> Option<Status> {
        self.under.get(path).copied()
    }

    /// Files git still knows that are gone from this directory.
    fn deleted_in(&self, dir: &str) -> Vec<String> {
        let mut gone: Vec<String> = self
            .own
            .iter()
            .filter(|(_, status)| **status == Status::Deleted)
            .filter_map(|(path, _)| {
                let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
                (parent == dir).then(|| name.to_owned())
            })
            .collect();
        gone.sort();
        gone
    }
}

/// A `git` that cannot be made to run anything by the repository it reads. `core.fsmonitor`
/// is a command a repository's own config may name, and `status` would start it.
fn git(cwd: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "color.ui=false",
        ])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn git_output(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = git(cwd).args(args).output().ok()?;
    output.status.success().then_some(output.stdout)
}

/// The absolute path a relative one names inside `cwd`, or why it is refused: absolute, a `..`,
/// `.git` anywhere, or anything that resolves outside `cwd`. The canonical path is what is then
/// opened, so the check and the read see one file.
pub fn within(cwd: &Path, relative: &str) -> Result<PathBuf> {
    let root = cwd
        .canonicalize()
        .with_context(|| format!("{} is not there", cwd.display()))?;
    let relative = relative.trim_matches('/');
    let relative = if relative == "." { "" } else { relative };
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(name) if name != ".git" => {}
            Component::CurDir => {}
            _ => bail!("{relative} is outside this thread's folder"),
        }
    }
    let full = root
        .join(relative)
        .canonicalize()
        .with_context(|| format!("{relative} is not there"))?;
    let inside = full
        .strip_prefix(&root)
        .map_err(|_| anyhow::anyhow!("{relative} is outside this thread's folder"))?;
    ensure!(
        !inside.components().any(|c| c.as_os_str() == ".git"),
        "{relative} is outside this thread's folder"
    );
    Ok(full)
}

/// Reads the tree's git state. Outside a repository the state is empty and says so.
pub fn read_state(cwd: &Path) -> TreeState {
    let now = now_ms();
    let Some(prefix) = git_output(cwd, &["rev-parse", "--show-prefix"]) else {
        return TreeState {
            read_at: now,
            ..TreeState::default()
        };
    };
    let prefix = String::from_utf8_lossy(&prefix).trim().to_owned();
    let mut state = TreeState {
        repository: true,
        read_at: now,
        ..TreeState::default()
    };
    let Ok(mut child) = git(cwd)
        .args([
            "status",
            "--porcelain=v1",
            "-z",
            "--ignored=matching",
            "--untracked-files=all",
            "--",
            ".",
        ])
        .stdout(Stdio::piped())
        .spawn()
    else {
        return state;
    };
    let mut reader = std::io::BufReader::new(child.stdout.take().expect("piped"));
    let mut records = 0;
    let mut field = Vec::new();
    loop {
        field.clear();
        if reader.read_until(0, &mut field).unwrap_or(0) == 0 {
            break;
        }
        if field.last() == Some(&0) {
            field.pop();
        }
        if field.len() < 4 {
            continue;
        }
        records += 1;
        if records > STATUS_LIMIT {
            state.partial = true;
            break;
        }
        let (x, y) = (field[0], field[1]);
        // A rename or copy names its source in the next field.
        if matches!(x, b'R' | b'C') {
            let mut source = Vec::new();
            let _ = reader.read_until(0, &mut source);
        }
        let Some(status) = Status::parse(x, y) else {
            continue;
        };
        // Porcelain paths are relative to the repository, whatever directory git ran in.
        let path = String::from_utf8_lossy(&field[3..]).into_owned();
        let Some(path) = path.strip_prefix(&prefix) else {
            continue;
        };
        let path = path.trim_end_matches('/').to_owned();
        if status == Status::Ignored {
            state.ignored.insert(path);
            continue;
        }
        let mut at = path.as_str();
        while let Some((parent, _)) = at.rsplit_once('/') {
            let entry = state.under.entry(parent.to_owned()).or_insert(status);
            if status.weight() > entry.weight() {
                *entry = status;
            }
            at = parent;
        }
        state.own.insert(path, status);
    }
    let _ = child.kill();
    let _ = child.wait();
    state
}

/// One directory level: directories first, then everything else, each case-insensitively.
pub fn list(cwd: &Path, dir: &str, state: &TreeState) -> Result<Vec<Entry>> {
    let full = within(cwd, dir)?;
    ensure!(full.is_dir(), "{dir} is not a folder");
    let dir = dir.trim_matches('/');
    let dir = if dir == "." { "" } else { dir };
    let join = |name: &str| {
        if dir.is_empty() {
            name.to_owned()
        } else {
            format!("{dir}/{name}")
        }
    };
    let mut entries = Vec::new();
    for item in std::fs::read_dir(&full)?.flatten().take(LIST_LIMIT) {
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(item.path()) else {
            continue;
        };
        let kind = if meta.file_type().is_symlink() {
            Kind::Symlink
        } else if meta.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        };
        let path = join(&name);
        entries.push(Entry {
            status: state.status(&path),
            within: (kind == Kind::Dir).then(|| state.within(&path)).flatten(),
            size: (kind == Kind::File).then_some(meta.len()),
            name,
            path,
            kind,
            missing: false,
        });
    }
    for name in state.deleted_in(dir) {
        if entries.iter().any(|e| e.name == name) {
            continue;
        }
        entries.push(Entry {
            path: join(&name),
            name,
            kind: Kind::File,
            size: None,
            status: Some(Status::Deleted),
            within: None,
            missing: true,
        });
    }
    entries.sort_by(|a, b| {
        (a.kind != Kind::Dir)
            .cmp(&(b.kind != Kind::Dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

const IMAGES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
    ("bmp", "image/bmp"),
    ("avif", "image/avif"),
];

/// Timeline previews have a separate budget from the source-code viewer. Screenshots
/// often exceed its 2 MiB image limit. Paths still pass the same tree boundary check.
pub const MEDIA_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct Media {
    pub bytes: u64,
    pub mime: String,
    /// None for unsupported or oversized files; the UI keeps a file link instead.
    pub data: Option<String>,
}

/// The type a file's extension says it is, for what the window can preview or play.
pub fn mime_for_extension(ext: &str) -> &'static str {
    IMAGES
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, m)| *m)
        .or(match ext {
            "mp4" | "m4v" => Some("video/mp4"),
            "webm" => Some("video/webm"),
            "mov" => Some("video/quicktime"),
            "mp3" => Some("audio/mpeg"),
            "m4a" => Some("audio/mp4"),
            "wav" => Some("audio/wav"),
            "ogg" => Some("audio/ogg"),
            "flac" => Some("audio/flac"),
            "pdf" => Some("application/pdf"),
            "glb" => Some("model/gltf-binary"),
            "gltf" => Some("model/gltf+json"),
            "obj" => Some("model/obj"),
            "stl" => Some("model/stl"),
            "ply" => Some("model/ply"),
            "pptx" => {
                Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
            }
            "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            "docx" => {
                Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
            }
            _ => None,
        })
        .unwrap_or("application/octet-stream")
}

pub fn media(cwd: &Path, path: &str) -> Result<Media> {
    let full = within(cwd, path)?;
    ensure!(std::fs::metadata(&full)?.is_file(), "{path} is not a file");
    let mut file = std::fs::File::open(&full)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "{path} is not a file");
    let ext = full
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = mime_for_extension(&ext);
    let mut result = Media {
        bytes: meta.len(),
        mime: mime.into(),
        data: None,
    };
    if mime != "application/octet-stream" && meta.len() <= MEDIA_LIMIT {
        let mut bytes = Vec::new();
        // Also bound the read if a running agent grows the file after metadata was read.
        (&mut file).take(MEDIA_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 <= MEDIA_LIMIT {
            result.data = Some(format!(
                "data:{mime};base64,{}",
                crate::view::base64(&bytes)
            ));
        }
    }
    Ok(result)
}

/// A file's text, bounded; an image as a data URL; a binary file as what it is.
pub fn read(cwd: &Path, path: &str, state: &TreeState) -> Result<FileText> {
    let full = within(cwd, path)?;
    let meta = std::fs::metadata(&full)?;
    ensure!(meta.is_file(), "{path} is not a file");
    let modified_at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    let mut text = FileText {
        path: path.trim_matches('/').to_owned(),
        bytes: meta.len(),
        modified_at,
        text: String::new(),
        lines: 0,
        truncated: false,
        binary: false,
        image: None,
        status: state.status(path.trim_matches('/')),
    };
    let mime = full.extension().and_then(|e| e.to_str()).and_then(|e| {
        IMAGES
            .iter()
            .find(|(ext, _)| ext.eq_ignore_ascii_case(e))
            .map(|(_, mime)| *mime)
    });
    if let Some(mime) = mime
        && meta.len() <= IMAGE_LIMIT
    {
        let bytes = std::fs::read(&full)?;
        text.image = Some(format!(
            "data:{mime};base64,{}",
            crate::view::base64(&bytes)
        ));
        return Ok(text);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&full)?
        .take(READ_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        text.binary = true;
        return Ok(text);
    }
    if bytes.len() as u64 > READ_LIMIT {
        bytes.truncate(READ_LIMIT as usize);
        text.truncated = true;
    }
    text.text = String::from_utf8_lossy(&bytes).into_owned();
    // The cut may land inside a character; lossy decoding leaves a replacement there, not a
    // failure.
    text.lines = text.text.lines().count() as u64;
    Ok(text)
}

/// What a save left on disk.
#[derive(Debug, Clone, Serialize)]
pub struct Saved {
    pub path: String,
    pub bytes: u64,
    pub modified_at: i64,
}

fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

/// A path that may not exist yet: its folder must, inside `cwd`, and its name must be a plain
/// one. The folder goes through `within`, so a symlinked folder cannot lead a new file outside.
fn within_new(cwd: &Path, relative: &str) -> Result<PathBuf> {
    let relative = relative.trim_matches('/');
    let (dir, name) = relative.rsplit_once('/').unwrap_or(("", relative));
    ensure!(
        !name.is_empty() && name != "." && name != ".." && name != ".git",
        "{relative} is not a name a file can have"
    );
    ensure!(
        !name.contains(['\\', '\0']) && name.len() <= 255,
        "{relative} is not a name a file can have"
    );
    Ok(within(cwd, dir)?.join(name))
}

/// Saves `text` over an existing file. `expect` is the modification time the editor read the
/// file at: when the disk has moved on since, nothing is written and the error says so. The
/// write goes to a file beside it and is renamed over, so a reader never sees half of it, and
/// the file keeps its permissions.
pub fn write(cwd: &Path, path: &str, text: &str, expect: Option<i64>) -> Result<Saved> {
    let full = within(cwd, path)?;
    let meta = std::fs::metadata(&full)?;
    ensure!(meta.is_file(), "{path} is not a file");
    ensure!(
        meta.len() <= READ_LIMIT,
        "{path} is larger than the editor reads, so saving would cut it short"
    );
    if let Some(expect) = expect {
        ensure!(
            modified_ms(&meta) == expect,
            "{path} changed on disk since it was opened"
        );
    }
    let dir = full.parent().context("a file has a folder")?;
    let staged = dir.join(format!(
        ".{}.orochi-save-{}",
        full.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    ));
    let written = (|| -> Result<()> {
        std::fs::write(&staged, text)?;
        std::fs::set_permissions(&staged, meta.permissions())?;
        std::fs::rename(&staged, &full)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written?;
    let meta = std::fs::metadata(&full)?;
    Ok(Saved {
        path: path.trim_matches('/').to_owned(),
        bytes: meta.len(),
        modified_at: modified_ms(&meta),
    })
}

/// A new empty file, or a new folder. Never over something that is there.
pub fn create(cwd: &Path, path: &str, folder: bool) -> Result<()> {
    let full = within_new(cwd, path)?;
    ensure!(!full.exists(), "{path} is already there");
    if folder {
        std::fs::create_dir(&full)?;
    } else {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&full)?;
    }
    Ok(())
}

/// Moves a file or a folder to another name inside the tree. Never over something that is
/// there, and never the tree's own root.
pub fn rename(cwd: &Path, from: &str, to: &str) -> Result<()> {
    ensure!(
        !from.trim_matches('/').is_empty(),
        "the folder itself is not renamed here"
    );
    let source = within(cwd, from)?;
    let target = within_new(cwd, to)?;
    ensure!(!target.exists(), "{to} is already there");
    std::fs::rename(source, target)?;
    Ok(())
}

/// The file as the last commit has it (or, `staged`, as the index has it): the other side of a
/// side-by-side diff. `None` where git has no such version — a new file, or no repository.
pub fn original(cwd: &Path, path: &str, staged: bool) -> Result<Option<String>> {
    let relative = path.trim_matches('/');
    for component in Path::new(relative).components() {
        ensure!(
            matches!(component, Component::Normal(name) if name != ".git"),
            "{relative} is outside this thread's folder"
        );
    }
    let spec = format!("{}:./{relative}", if staged { "" } else { "HEAD" });
    let Some(bytes) = git_output(cwd, &["show", &spec]) else {
        return Ok(None);
    };
    ensure!(
        bytes.len() as u64 <= READ_LIMIT,
        "{relative} is larger than the viewer reads"
    );
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Every file a name search considers: git's own list, or a bounded walk outside a repository.
fn every_file(cwd: &Path) -> Vec<String> {
    if let Some(list) = git_output(
        cwd,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    ) {
        let mut files: Vec<String> = String::from_utf8_lossy(&list)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        files.dedup();
        return files;
    }
    walkdir::WalkDir::new(cwd)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !matches!(
                    e.file_name().to_str(),
                    Some(".git" | "node_modules" | "target")
                )
        })
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .take(WALK_LIMIT)
        .filter_map(|e| {
            e.path()
                .strip_prefix(cwd)
                .ok()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}

/// How well `path` answers `query`: a basename containing it, a path containing it, the
/// letters in order. `None` when it does not answer at all.
fn rank(path: &str, query: &str) -> Option<u8> {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    if name.contains(query) {
        return Some(0);
    }
    if lower.contains(query) {
        return Some(1);
    }
    let mut letters = lower.chars();
    query
        .chars()
        .all(|wanted| letters.any(|c| c == wanted))
        .then_some(2)
}

/// Files by name, or lines by content. `None`: content search needs a repository.
pub fn find(cwd: &Path, query: &str, by: By, limit: usize) -> Result<Option<Vec<Hit>>> {
    let limit = limit.clamp(1, 200);
    let query = query.trim();
    if query.chars().count() < 2 {
        return Ok(Some(vec![]));
    }
    let cwd = within(cwd, "")?;
    match by {
        By::Name => {
            let query = query.to_lowercase();
            let mut hits: Vec<(u8, String)> = every_file(&cwd)
                .into_iter()
                .filter_map(|path| rank(&path, &query).map(|r| (r, path)))
                .collect();
            hits.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then(a.1.len().cmp(&b.1.len()))
                    .then(a.1.cmp(&b.1))
            });
            Ok(Some(
                hits.into_iter()
                    .take(limit)
                    .map(|(_, path)| Hit {
                        path,
                        line: None,
                        text: None,
                    })
                    .collect(),
            ))
        }
        By::Content => {
            if git_output(&cwd, &["rev-parse", "--is-inside-work-tree"]).is_none() {
                return Ok(None);
            }
            // Read only as far as the answer needs: a two-letter query in a large repository
            // matches more than anyone reads.
            let mut child = git(&cwd)
                .args([
                    "grep",
                    "-n",
                    "-I",
                    "-i",
                    "-z",
                    "-F",
                    "--untracked",
                    "--no-textconv",
                    "-e",
                    query,
                    "--",
                ])
                .stdout(Stdio::piped())
                .spawn()?;
            let reader = std::io::BufReader::new(child.stdout.take().expect("piped"));
            let mut hits = Vec::new();
            for line in reader.split(b'\n') {
                let Ok(line) = line else { break };
                let mut fields = line.splitn(3, |b| *b == 0);
                let (Some(path), Some(number), Some(text)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                hits.push(Hit {
                    path: String::from_utf8_lossy(path).into_owned(),
                    line: String::from_utf8_lossy(number).parse().ok(),
                    text: Some(orochi::context::bounded(
                        String::from_utf8_lossy(text).trim(),
                        300,
                    )),
                });
                if hits.len() >= limit {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            Ok(Some(hits))
        }
    }
}

/// What a path written in a message names on this disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Located {
    /// Where it is in the thread's folder; none for one outside it, which the window only shows
    /// in its folder and never reads or opens.
    pub path: Option<String>,
    pub full: String,
    pub dir: bool,
    /// Opening it would run it, so the window does not offer to.
    pub runs: bool,
    /// When it was last written, so a preview is not an older one's.
    pub modified_at: i64,
}

/// A path as a message wrote it, and the folders it may be a bare name in.
#[derive(Debug, serde::Deserialize)]
pub struct Written {
    pub path: String,
    #[serde(default)]
    pub near: Vec<String>,
}

/// What each of the paths written in a message names, in the order asked.
pub fn locate_all(cwd: &Path, paths: &[Written]) -> Vec<Option<Located>> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    paths
        .iter()
        .take(500)
        .map(|w| {
            locate(
                cwd,
                home.as_deref(),
                &w.path,
                &w.near[..w.near.len().min(8)],
            )
        })
        .collect()
}

/// Finds what `path` names: from the thread's folder, the home folder or the root, and a bare
/// name also in `near`, the folders the same message wrote out. None where nothing is there. It
/// looks and reads nothing; a network share is not even looked for.
pub fn locate(cwd: &Path, home: Option<&Path>, path: &str, near: &[String]) -> Option<Located> {
    let expand = |path: &str| {
        if path.is_empty() || path.starts_with("//") || path.contains(['\\', '\0']) {
            return None;
        }
        match path.strip_prefix("~/") {
            Some(rest) => Some(home?.join(rest)),
            None => Some(cwd.join(path)),
        }
    };
    let mut places = vec![expand(path)?];
    if !path.contains('/') {
        places.extend(near.iter().filter_map(|dir| Some(expand(dir)?.join(path))));
    }
    let full = places.iter().find_map(|place| place.canonicalize().ok())?;
    let meta = std::fs::metadata(&full).ok()?;
    let inside = cwd
        .canonicalize()
        .ok()
        .and_then(|root| full.strip_prefix(root).map(Path::to_path_buf).ok())
        .filter(|inside| !inside.components().any(|c| c.as_os_str() == ".git"));
    let written = |path: &Path| path.to_string_lossy().replace('\\', "/");
    Some(Located {
        path: inside.as_deref().map(written),
        dir: meta.is_dir(),
        runs: meta.is_file() && runs(&full, &meta),
        modified_at: modified_ms(&meta),
        full: full.to_string_lossy().into_owned(),
    })
}

fn runs(path: &Path, meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 != 0 {
            return true;
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    [
        "app",
        "command",
        "terminal",
        "tool",
        "workflow",
        "scpt",
        "applescript",
        "pkg",
        "mpkg",
        "dmg",
        "jar",
        "exe",
        "msi",
        "bat",
        "cmd",
        "com",
        "ps1",
        "vbs",
        "lnk",
        "desktop",
        "fileloc",
        "inetloc",
        "webloc",
        "url",
    ]
    .contains(&ext.as_str())
}

/// Shows a file or a folder anywhere on this machine in its folder: it is pointed at, never
/// opened, so what an agent wrote as a path cannot start anything.
pub fn reveal(full: &str) -> Result<()> {
    let full = Path::new(full);
    ensure!(full.is_absolute(), "not a whole path");
    launch(
        full.canonicalize()
            .with_context(|| format!("{} is not there", full.display()))?,
        true,
    )
}

/// Opens a file in the program the system gives it, or shows it in its folder. A path only,
/// never a URL, and only one `within` allowed.
pub fn open(cwd: &Path, path: &str, reveal: bool) -> Result<()> {
    launch(within(cwd, path)?, reveal)
}

fn launch(full: PathBuf, reveal: bool) -> Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("/usr/bin/open");
        if reveal {
            command.arg("-R");
        }
        command.arg(&full);
        command
    } else {
        let mut command = Command::new("xdg-open");
        let target = if reveal {
            full.parent().map(Path::to_path_buf).unwrap_or(full)
        } else {
            full
        };
        command.arg(target);
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not open it")?;
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}
