//! The Chrome Orochi puts in for itself (macOS): Google's own release, taken from Google, kept
//! under `<data>/toolchain/chrome/`, and looked at again once a day. Chrome for Testing and a
//! Chromium build are not it: only the release Google signs carries Apple's entitlement for
//! passkeys, which is why the signature is what is checked — Google publishes no checksum for
//! a release and gives it no address of its own.
use anyhow::{Context, Result, bail, ensure};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Google's address for the current stable release. `OROCHI_CHROME_DIST` names another.
pub const DOWNLOAD: &str =
    "https://dl.google.com/chrome/mac/universal/stable/GGRO/googlechrome.dmg";
/// What `codesign` must find true of the application: it is Chrome, and Google signed it.
const SIGNED: &str = r#"identifier "com.google.Chrome" and anchor apple generic and certificate leaf[subject.OU] = "EQHXZ8M8AV""#;
const APP: &str = "Google Chrome.app";
/// How often the release is looked at again.
const EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

pub fn home(data: &Path) -> PathBuf {
    crate::setup::toolchain(data).join("chrome")
}

/// The Chrome Orochi put in, where it has.
pub fn own(data: &Path) -> Option<PathBuf> {
    let chrome = home(data)
        .join("current")
        .join(APP)
        .join("Contents/MacOS/Google Chrome");
    chrome.is_file().then_some(chrome)
}

/// Whether Orochi keeps a Chrome of its own here: on a Mac, with the browser on, where the
/// settings neither ask for Servo alone nor name a browser. `OROCHI_NO_CHROME` says no: a
/// test reaches nothing outside the machine.
pub fn wanted(config: &crate::config::BrowserConfig) -> bool {
    cfg!(target_os = "macos")
        && std::env::var_os("OROCHI_NO_CHROME").is_none()
        && config.enabled
        && config.engine != crate::config::BrowserEngine::Servo
        && config.chrome.is_none()
}

fn address() -> String {
    std::env::var("OROCHI_CHROME_DIST").unwrap_or_else(|_| DOWNLOAD.to_owned())
}

async fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<String> {
    let output = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .with_context(|| format!("could not run {program}"))?;
    ensure!(
        output.status.success(),
        "{program} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Takes the application out of a disk image and makes it the current one. Nothing is kept
/// of an image whose application Google did not sign, and the image is let go either way.
pub async fn adopt(data: &Path, image: &Path) -> Result<String> {
    let home = home(data);
    std::fs::create_dir_all(&home)?;
    let stage = tempfile::Builder::new()
        .prefix(".chrome-")
        .tempdir_in(&home)?;
    let mount = stage.path().join("image");
    std::fs::create_dir_all(&mount)?;
    let os = std::ffi::OsStr::new;
    run(
        "/usr/bin/hdiutil",
        &[
            os("attach"),
            os("-nobrowse"),
            os("-readonly"),
            os("-noautoopen"),
            os("-mountpoint"),
            mount.as_os_str(),
            image.as_os_str(),
        ],
    )
    .await?;
    let taken = take(&home, &mount, stage.path()).await;
    let _ = run(
        "/usr/bin/hdiutil",
        &[os("detach"), os("-force"), mount.as_os_str()],
    )
    .await;
    taken
}

async fn take(home: &Path, mount: &Path, stage: &Path) -> Result<String> {
    let os = std::ffi::OsStr::new;
    let from = mount.join(APP);
    ensure!(from.is_dir(), "the disk image holds no {APP}");
    let copy = stage.join(APP);
    run("/usr/bin/ditto", &[from.as_os_str(), copy.as_os_str()]).await?;
    // The copy is what will run, so the copy is what is checked.
    run(
        "/usr/bin/codesign",
        &[
            os("--verify"),
            os("--deep"),
            os(&format!("-R={SIGNED}")),
            copy.as_os_str(),
        ],
    )
    .await
    .context("the application is not the Chrome Google signs; refusing to install it")?;
    let version = run(
        "/usr/bin/plutil",
        &[
            os("-extract"),
            os("CFBundleShortVersionString"),
            os("raw"),
            copy.join("Contents/Info.plist").as_os_str(),
        ],
    )
    .await?;
    ensure!(
        !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.'),
        "the application names no version"
    );
    let place = home.join(&version);
    if place.exists() {
        std::fs::remove_dir_all(&place)?;
    }
    std::fs::create_dir_all(&place)?;
    std::fs::rename(&copy, place.join(APP))?;
    #[cfg(unix)]
    {
        let link = stage.join("current");
        std::os::unix::fs::symlink(&version, &link)?;
        std::fs::rename(&link, home.join("current"))?;
    }
    // An older release is of no use once the next one is in; one that is running keeps its
    // files until it ends.
    for entry in std::fs::read_dir(home)?.flatten() {
        let name = entry.file_name();
        let old = name.to_string_lossy();
        if old != version && old.starts_with(|c: char| c.is_ascii_digit()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(version)
}

/// Puts in the current release, or does nothing where the one held is still it. Answers the
/// version put in.
pub async fn install(data: &Path) -> Result<Option<String>> {
    ensure!(
        cfg!(target_os = "macos"),
        "Orochi puts in a Chrome of its own on macOS only"
    );
    let home = home(data);
    std::fs::create_dir_all(&home)?;
    let client = reqwest::Client::builder()
        .user_agent(format!("orochi/{}", env!("CARGO_PKG_VERSION")))
        .build()?;
    let mut response = client.get(address()).send().await?.error_for_status()?;
    let tag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let held = std::fs::read_to_string(home.join("release")).unwrap_or_default();
    if own(data).is_some() && !tag.is_empty() && held.trim() == tag {
        return Ok(None);
    }
    let stage = tempfile::Builder::new()
        .prefix(".download-")
        .tempdir_in(&home)?;
    let image = stage.path().join("googlechrome.dmg");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&image)?;
        while let Some(chunk) = response.chunk().await? {
            file.write_all(&chunk)?;
        }
    }
    let version = adopt(data, &image).await?;
    std::fs::write(home.join("release"), &tag)?;
    Ok(Some(version))
}

fn due(data: &Path) -> bool {
    let looked = home(data).join("looked");
    let recent = std::fs::metadata(&looked)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < EVERY);
    if recent {
        return false;
    }
    std::fs::create_dir_all(home(data)).is_ok() && std::fs::write(&looked, "").is_ok()
}

/// Starts `orochi --internal-chrome <data>` on its own when the daily look is due: the first
/// one puts Chrome in, a later one takes Google's next release. Never waits, never fails the
/// caller. At rest it costs one `stat` a call.
pub fn spawn_if_due(config: &crate::config::BrowserConfig, data: &Path) {
    if !wanted(config) || !due(data) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = std::process::Command::new(exe);
    command
        .arg("--internal-chrome")
        .arg(data)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let _ = command.spawn();
}

/// `orochi --internal-chrome <data>`: one look at Google's release, under a lock so that two
/// never copy at once.
pub fn serve(args: &[std::ffi::OsString]) -> ExitCode {
    let Some(data) = args.first().map(PathBuf::from) else {
        eprintln!("orochi: invalid chrome arguments");
        return ExitCode::from(2);
    };
    let outcome = (|| -> Result<Option<String>> {
        std::fs::create_dir_all(home(&data))?;
        let lock = std::fs::File::create(home(&data).join("lock"))?;
        if lock.try_lock().is_err() {
            bail!("another install is under way");
        }
        tokio::runtime::Runtime::new()?.block_on(install(&data))
    })();
    match outcome {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("orochi: chrome: {error:#}");
            ExitCode::FAILURE
        }
    }
}
