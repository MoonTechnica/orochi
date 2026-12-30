//! The window delegates mobile administration to a user LaunchAgent when login startup is on.
use crate::remote::Remote;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, to_value};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub enum Command {
    Status,
    Enable,
    Disable,
    Pair,
    PairSecurely,
    Name(String),
    CloneDir(String),
    Devices,
    Revoke(String),
    Asking,
    Decide(String, bool),
}

impl Command {
    async fn apply(self, remote: &Remote, agent: bool) -> Result<Value> {
        Ok(match self {
            Self::Status => to_value(remote.status())?,
            Self::Enable if agent => {
                remote.set_enabled(true)?;
                remote.resume_with_port(false).await;
                to_value(remote.status())?
            }
            Self::Enable => to_value(remote.enable().await?)?,
            Self::Disable => to_value(remote.disable().await?)?,
            Self::Pair => to_value(remote.pair()?)?,
            Self::PairSecurely => to_value(remote.pair_securely().await?)?,
            Self::Name(name) => to_value(remote.set_name(&name)?)?,
            Self::CloneDir(path) => to_value(remote.set_clone_dir(&path)?)?,
            Self::Devices => to_value(remote.devices())?,
            Self::Asking => to_value(remote.asking())?,
            Self::Decide(id, allow) => to_value(remote.decide(&id, allow))?,
            Self::Revoke(id) => to_value(remote.revoke(&id)?)?,
        })
    }
}

pub async fn command(remote: &Remote, command: Command) -> Result<Value> {
    #[cfg(target_os = "macos")]
    if installed(remote.data()) {
        match mac::call(remote.data(), &command).await {
            Ok(answer) => {
                let mut answer = answer.map_err(anyhow::Error::msg)?;
                if matches!(command, Command::Status) {
                    answer["login_enabled"] = Value::Bool(true);
                }
                return Ok(answer);
            }
            Err(error) => match command {
                Command::Status | Command::Enable | Command::Disable => {
                    if matches!(command, Command::Enable | Command::Disable) {
                        remote.set_enabled(matches!(command, Command::Enable))?;
                    }
                    let mut status = remote.status();
                    if status.enabled {
                        status.error = Some(format!("{error:#}"));
                    }
                    return Ok(to_value(status)?);
                }
                Command::Devices => {}
                _ => return Err(error),
            },
        }
    }
    command.apply(remote, false).await
}

#[cfg(not(target_os = "macos"))]
pub fn installed(_: &Path) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub use mac::{configure, installed, serve};

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use anyhow::{Context, anyhow, bail, ensure};
    use sha2::{Digest, Sha256};
    use std::{
        fs::{self, File},
        io::{ErrorKind, Write},
        os::{
            fd::AsRawFd,
            unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
        path::PathBuf,
        process::Command as Process,
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{UnixListener, UnixStream},
        time::{interval, timeout},
    };

    const TIMEOUT: Duration = Duration::from_secs(8);
    const MAX_REQUEST: u64 = 16 * 1024;

    fn label(data: &Path) -> String {
        let resolved = data.canonicalize().unwrap_or_else(|_| data.to_path_buf());
        let hash = Sha256::digest(resolved.as_os_str().as_encoded_bytes());
        format!(
            "dev.orochi.mobile.{:x}",
            u64::from_be_bytes(hash[..8].try_into().unwrap())
        )
    }

    fn plist_path(data: &Path) -> Result<PathBuf> {
        let home = std::env::var_os("HOME").context("no home directory")?;
        Ok(PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", label(data))))
    }

    fn uid() -> libc::uid_t {
        // SAFETY: reads only the effective UID of this process.
        unsafe { libc::geteuid() }
    }

    fn socket_path(data: &Path) -> PathBuf {
        // A fixed base is shared by Finder and launchd, and fits even if the data path is long.
        PathBuf::from(format!("/tmp/{}-{}.sock", label(data), uid()))
    }

    fn verify_peer(stream: &UnixStream) -> Result<()> {
        let (mut peer, mut group) = (0, 0);
        // SAFETY: the fd and both writable out-pointers stay valid for the call.
        let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut peer, &mut group) };
        ensure!(
            result == 0 && peer == uid(),
            "Orochi mobile control belongs to another user"
        );
        Ok(())
    }

    pub fn installed(data: &Path) -> bool {
        plist_path(data).is_ok_and(|path| path.is_file())
    }

    fn xml(path: &Path) -> String {
        path.display()
            .to_string()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    fn plist(data: &Path, config: &Path, binary: &Path) -> String {
        let label = label(data);
        let binary = xml(binary);
        let data = xml(data);
        let config = xml(config);
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array>
<string>{binary}</string><string>--login-agent</string><string>--data</string><string>{data}</string>
<string>--config</string><string>{config}</string>
</array>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><true/>
<key>ProcessType</key><string>Background</string>
</dict></plist>
"#
        )
    }

    fn change(data: &Path, config: &Path, binary: &Path, enabled: bool) -> Result<()> {
        let path = plist_path(data)?;
        let domain = format!("gui/{}", uid());
        let job = format!("{domain}/{}", label(data));
        let launchctl = || Process::new("/bin/launchctl");
        if enabled {
            ensure!(
                binary.is_file(),
                "The Orochi mobile server executable is missing"
            );
            ensure!(
                !binary
                    .components()
                    .any(|part| part.as_os_str() == "AppTranslocation"),
                "Move Orochi to Applications before enabling login startup"
            );
            fs::create_dir_all(path.parent().context("no LaunchAgents folder")?)?;
            let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
            let mut file = File::options()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&temporary)?;
            let written = file
                .write_all(plist(data, config, binary).as_bytes())
                .and_then(|()| fs::rename(&temporary, &path));
            if written.is_err() {
                let _ = fs::remove_file(&temporary);
            }
            written?;
            let answer = launchctl()
                .args(["bootstrap", &domain])
                .arg(&path)
                .output()?;
            if !answer.status.success() {
                fs::remove_file(&path)?;
                bail!(
                    "launchctl could not start Orochi: {}",
                    String::from_utf8_lossy(&answer.stderr).trim()
                );
            }
        } else {
            let answer = launchctl().args(["bootout", &job]).output()?;
            // A previously unloaded job can still have a plist on disk.
            if !answer.status.success()
                && launchctl().args(["print", &job]).output()?.status.success()
            {
                bail!(
                    "launchctl could not stop Orochi: {}",
                    String::from_utf8_lossy(&answer.stderr).trim()
                );
            }
            match fs::remove_file(&path) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
        Ok(())
    }

    pub async fn configure(remote: &Remote, binary: &Path, enabled: bool) -> Result<Value> {
        if installed(remote.data()) != enabled {
            let data = remote.data().canonicalize()?;
            let config = std::path::absolute(remote.config())?;
            let binary = binary.to_path_buf();
            if enabled {
                remote.stop().await;
            }
            let result =
                tokio::task::spawn_blocking(move || change(&data, &config, &binary, enabled))
                    .await?;
            if !installed(remote.data()) {
                remote.resume().await;
            }
            result?;
            if enabled {
                for _ in 0..20 {
                    if call(remote.data(), &Command::Status).await.is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
        command(remote, Command::Status).await
    }

    pub(super) async fn call(data: &Path, command: &Command) -> Result<Result<Value, String>> {
        timeout(TIMEOUT, async {
            let mut stream = UnixStream::connect(socket_path(data))
                .await
                .context("The background mobile server is starting")?;
            verify_peer(&stream)?;
            stream.write_all(&serde_json::to_vec(command)?).await?;
            stream.shutdown().await?;
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await?;
            Ok(serde_json::from_slice(&response)?)
        })
        .await
        .map_err(|_| anyhow!("The background mobile server did not respond"))?
    }

    pub async fn serve(remote: &Remote) -> Result<()> {
        let folder = remote.data().join("remote");
        fs::create_dir_all(&folder)?;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        let owner = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("login.lock"))?;
        owner
            .try_lock()
            .context("The background mobile server is already running")?;
        let path = socket_path(remote.data());
        match fs::symlink_metadata(&path) {
            Ok(info) => {
                ensure!(
                    info.uid() == uid() && info.file_type().is_socket(),
                    "Orochi's mobile control socket is unavailable"
                );
                fs::remove_file(&path)?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let mut retry = interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = retry.tick() => {
                    if remote.enabled() {
                        remote.resume_with_port(false).await;
                    } else {
                        remote.stop().await;
                    }
                }
                stream = listener.accept() => {
                    let (mut stream, _) = stream?;
                    if verify_peer(&stream).is_err() {
                        continue;
                    }
                    let _ = timeout(TIMEOUT, async {
                        let mut request = Vec::new();
                        (&mut stream).take(MAX_REQUEST).read_to_end(&mut request).await?;
                        let command: Command = serde_json::from_slice(&request)?;
                        let response = command.apply(remote, true).await.map_err(|error| format!("{error:#}"));
                        stream.write_all(&serde_json::to_vec(&response)?).await?;
                        Ok::<(), anyhow::Error>(())
                    }).await;
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_launch_agent_runs_the_headless_binary_and_escapes_paths() {
            let data = Path::new("/a & b/<data>");
            let manifest = plist(
                data,
                Path::new("/a & b/config.toml"),
                Path::new("/Applications/Orochi.app/Contents/MacOS/orochi-remote"),
            );
            assert!(manifest.contains("<string>--login-agent</string>"));
            assert!(manifest.contains("<string>/a &amp; b/&lt;data&gt;</string>"));
            assert!(manifest.contains("<string>/a &amp; b/config.toml</string>"));
            assert!(manifest.contains("<key>KeepAlive</key><true/>"));
            assert!(socket_path(data).as_os_str().len() < 104);
        }
    }
}
