//! One writer per simulator. Two agents tapping the same screen undo each other, so driving
//! a device takes a lock on a file named for it; the lock goes with the process, however it
//! ends, so nothing is left to clean up.
use anyhow::{Result, bail};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::fd::AsRawFd,
    path::Path,
};

pub struct Lease {
    _file: File,
}

pub fn take(data: &Path, udid: &str, holder: &str) -> Result<Lease> {
    let dir = data.join("simulator");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("lease-{udid}"));
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    // SAFETY: flock on a descriptor this process owns.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let mut who = String::new();
        let _ = file.read_to_string(&mut who);
        bail!(
            "{udid} is being driven by another agent session ({}); use another simulator, or look at it with simulator_screenshot and simulator_snapshot",
            who.lines().next().unwrap_or_default().trim()
        );
    }
    file.set_len(0)?;
    file.seek(SeekFrom::Start(0))?;
    write!(file, "{holder}")?;
    Ok(Lease { _file: file })
}

/// The session driving a simulator and the folder it works in, while one is (`holder` is
/// written by `take` as the scope, then the folder on the next line).
pub fn driver(data: &Path, udid: &str) -> Option<(String, Option<std::path::PathBuf>)> {
    let path = data.join("simulator").join(format!("lease-{udid}"));
    let mut file = File::open(&path).ok()?;
    // SAFETY: flock on a descriptor this process owns; a shared lock is refused only while
    // someone holds the device, and is let go at once.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        return None;
    }
    let mut who = String::new();
    file.read_to_string(&mut who).ok()?;
    let mut lines = who.lines();
    let scope = lines.next()?.trim().to_owned();
    let cwd = lines
        .next()
        .map(|l| std::path::PathBuf::from(l.trim()))
        .filter(|p| p.is_absolute());
    Some((scope, cwd))
}

/// Whether any session drives a simulator or an emulator now, asked of the locks alone.
pub fn any(data: &Path) -> bool {
    std::fs::read_dir(data.join("simulator"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|name| name.strip_prefix("lease-").map(str::to_owned))
        .any(|udid| driver(data, &udid).is_some())
}

/// How long a person's touch keeps the simulator theirs.
pub const PERSON_SECS: u64 = 20;

fn marker(data: &Path, udid: &str) -> std::path::PathBuf {
    data.join("simulator").join(format!("person-{udid}"))
}

/// The device (a paired phone) whose touch is recent enough to have the simulator, if any.
/// The person comes first: an agent that meets this waits and asks again, rather than undoing
/// what a finger is doing.
pub fn person_driving(data: &Path, udid: &str) -> Option<String> {
    let path = marker(data, udid);
    let age = std::fs::metadata(&path)
        .ok()?
        .modified()
        .ok()?
        .elapsed()
        .ok()?;
    (age.as_secs() < PERSON_SECS).then(|| std::fs::read_to_string(&path).unwrap_or_default())
}

/// A phone takes (or keeps) the simulator. Another phone with a recent touch has it already.
pub fn person_take(data: &Path, udid: &str, device: &str) -> Result<()> {
    if let Some(other) = person_driving(data, udid)
        && other != device
    {
        bail!("another phone is controlling this simulator");
    }
    std::fs::create_dir_all(data.join("simulator"))?;
    std::fs::write(marker(data, udid), device)?;
    Ok(())
}

pub fn person_release(data: &Path, udid: &str, device: &str) {
    if person_driving(data, udid).is_none_or(|d| d == device) {
        let _ = std::fs::remove_file(marker(data, udid));
    }
}

/// The session driving a simulator, if one does (its lease is held).
pub fn agent_driving(data: &Path, udid: &str) -> Option<String> {
    let path = data.join("simulator").join(format!("lease-{udid}"));
    let mut file = File::open(&path).ok()?;
    // SAFETY: flock on a descriptor this process owns; a shared lock fails only while an
    // exclusive one is held, and is dropped with the file.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        return None;
    }
    let mut who = String::new();
    let _ = file.read_to_string(&mut who);
    Some(who.trim().to_owned())
}
