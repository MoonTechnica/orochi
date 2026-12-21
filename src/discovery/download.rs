//! Large, pinned ACP distributions can take longer than one setup window.
//! Keep an interrupted transfer outside the install directory. Every byte,
//! including a cached prefix, is hashed before the caller can unpack it.
use crate::harness::Archive;
use anyhow::{Result, ensure};
use reqwest::{StatusCode, header};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;

const MAX_ARCHIVE: u64 = 1 << 30;

struct Transfer {
    file: Option<NamedTempFile>,
    partial: PathBuf,
    resumable: bool,
}

// Also runs when the setup timeout cancels the download future.
impl Drop for Transfer {
    fn drop(&mut self) {
        if self.resumable
            && let Some(file) = self.file.take()
            && file
                .as_file()
                .metadata()
                .is_ok_and(|m| (1..MAX_ARCHIVE).contains(&m.len()))
        {
            let _ = file.persist(&self.partial);
        }
    }
}

fn remaining_range(header: &str, offset: u64) -> Option<u64> {
    let (range, total) = header.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    let total = total.parse::<u64>().ok()?;
    (first.parse::<u64>().ok()? == offset
        && last.parse::<u64>().ok()?.checked_add(1)? == total
        && offset < total
        && total <= MAX_ARCHIVE)
        .then_some(total)
}

pub(super) async fn verified(archive: &Archive, cache: &Path) -> Result<NamedTempFile> {
    let sum = archive.sha256.to_ascii_lowercase();
    ensure!(
        sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid archive checksum"
    );
    let partial = cache.join(format!(".acp-{sum}.part"));
    let offset = std::fs::symlink_metadata(&partial)
        .ok()
        .filter(|m| m.is_file() && m.len() < MAX_ARCHIVE)
        .map_or(0, |m| m.len());
    let client = reqwest::Client::builder()
        .user_agent(concat!("orochi/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(90))
        .build()?;
    let get = || {
        client
            .get(&archive.archive)
            .header(header::ACCEPT_ENCODING, "identity")
    };
    let mut resume_total = None;
    let mut response = if offset > 0 {
        let ranged = get()
            .header(header::RANGE, format!("bytes={offset}-"))
            .send()
            .await?;
        if ranged.status() == StatusCode::PARTIAL_CONTENT {
            resume_total = ranged
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| remaining_range(value, offset))
                .filter(|total| ranged.content_length().is_none_or(|n| n == total - offset));
        }
        if ranged.status() == StatusCode::RANGE_NOT_SATISFIABLE
            || (ranged.status() == StatusCode::PARTIAL_CONTENT && resume_total.is_none())
        {
            // The server cannot continue this prefix. Request the complete
            // file once. Never join a complete response onto cached bytes.
            drop(ranged);
            let _ = std::fs::remove_file(&partial);
            get().send().await?
        } else {
            ranged
        }
    } else {
        get().send().await?
    }
    .error_for_status()?;
    let mut file = NamedTempFile::new_in(cache)?;
    let mut hasher = Sha256::new();
    let mut size = 0;
    let total = match response.status() {
        StatusCode::PARTIAL_CONTENT if resume_total.is_some() => {
            let mut cached = std::fs::File::open(&partial)?.take(offset);
            let mut buffer = vec![0; 256 * 1024];
            loop {
                let n = cached.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n])?;
                hasher.update(&buffer[..n]);
                size += n as u64;
            }
            ensure!(size == offset, "incomplete cached archive prefix");
            resume_total
        }
        StatusCode::OK => {
            if offset > 0 {
                let _ = std::fs::remove_file(&partial);
            }
            response.content_length()
        }
        status => anyhow::bail!("unexpected archive response {status}"),
    };
    ensure!(
        total.is_none_or(|n| n <= MAX_ARCHIVE),
        "the archive is larger than 1 GiB"
    );
    let mut transfer = Transfer {
        file: Some(file),
        partial,
        resumable: response.status() == StatusCode::PARTIAL_CONTENT
            || response
                .headers()
                .get(header::ACCEPT_RANGES)
                .is_some_and(|v| v == "bytes"),
    };
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len() as u64;
        if size > total.unwrap_or(MAX_ARCHIVE) {
            transfer.resumable = false;
            anyhow::bail!("the archive exceeds its size limit");
        }
        hasher.update(&chunk);
        transfer.file.as_mut().unwrap().write_all(&chunk)?;
    }
    ensure!(
        total.is_none_or(|n| n == size),
        "incomplete archive response"
    );
    let file = transfer.file.take().unwrap();
    let _ = std::fs::remove_file(&transfer.partial);
    ensure!(
        format!("{:x}", hasher.finalize()) == sum,
        "the archive does not match its pinned checksum; nothing was installed"
    );
    file.as_file().sync_all()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        task::JoinHandle,
    };

    const START: &str = "200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: 6\r\n\r\nabc";
    const END: &str =
        "206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\ndef";
    const FULL: &str = "200 OK\r\nContent-Length: 6\r\n\r\nabcdef";

    async fn serve(replies: Vec<&'static str>) -> (Archive, JoinHandle<Vec<bool>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let archive = Archive {
            archive: format!("http://{}/download", listener.local_addr().unwrap()),
            cmd: "./muse".into(),
            sha256: format!("{:x}", Sha256::digest(b"abcdef")),
        };
        let server = tokio::spawn(async move {
            let mut ranges = vec![];
            for reply in replies {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut range = false;
                loop {
                    let mut line = String::new();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if line.to_lowercase().starts_with("range:") {
                        assert_eq!(line.trim().to_lowercase(), "range: bytes=3-");
                        range = true;
                    }
                }
                ranges.push(range);
                stream
                    .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                    .await
                    .unwrap();
                stream.shutdown().await.unwrap();
            }
            ranges
        });
        (archive, server)
    }

    #[tokio::test]
    async fn an_interrupted_archive_is_resumed_and_checked_from_byte_zero() {
        let cache = tempfile::tempdir().unwrap();
        let (archive, server) = serve(vec![START, END]).await;
        assert!(verified(&archive, cache.path()).await.is_err());
        let path = cache.path().join(format!(".acp-{}.part", archive.sha256));
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        let ready = verified(&archive, cache.path()).await.unwrap();
        assert_eq!(std::fs::read(ready.path()).unwrap(), b"abcdef");
        assert!(!path.exists());
        assert_eq!(server.await.unwrap(), [false, true]);
    }

    #[tokio::test]
    async fn range_ignored_or_unavailable_restarts_with_a_complete_response() {
        for (replies, expected) in [
            (vec![FULL], vec![true]),
            (
                vec![
                    "206 Partial Content\r\nContent-Range: bytes 2-5/6\r\nContent-Length: 4\r\n\r\ncdef",
                    FULL,
                ],
                vec![true, false],
            ),
            (
                vec![
                    "206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 2\r\n\r\nef",
                    FULL,
                ],
                vec![true, false],
            ),
            (
                vec![
                    "416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n",
                    FULL,
                ],
                vec![true, false],
            ),
        ] {
            let cache = tempfile::tempdir().unwrap();
            let (archive, server) = serve(replies).await;
            let path = cache.path().join(format!(".acp-{}.part", archive.sha256));
            std::fs::write(&path, b"abc").unwrap();
            let ready = verified(&archive, cache.path()).await.unwrap();
            assert_eq!(std::fs::read(ready.path()).unwrap(), b"abcdef");
            assert_eq!(server.await.unwrap(), expected);
            assert!(!path.exists());
        }
    }

    #[tokio::test]
    async fn a_corrupt_cache_cannot_be_installed_or_survive_a_checksum_failure() {
        let cache = tempfile::tempdir().unwrap();
        let (archive, server) = serve(vec![END]).await;
        let path = cache.path().join(format!(".acp-{}.part", archive.sha256));
        std::fs::write(&path, b"xyz").unwrap();
        let error = verified(&archive, cache.path()).await.unwrap_err();
        assert!(error.to_string().contains("pinned checksum"));
        assert_eq!(server.await.unwrap(), [true]);
        assert!(!path.exists());
    }

    #[test]
    fn only_an_exact_bounded_remainder_can_be_appended() {
        assert_eq!(remaining_range("bytes 3-5/6", 3), Some(6));
        for range in [
            "bytes 0-5/6",
            "bytes 4-5/6",
            "bytes 3-6/6",
            "bytes 3-5/*",
            "bytes 3-1073741824/1073741825",
            "bytes 3-18446744073709551615/3",
        ] {
            assert_eq!(remaining_range(range, 3), None, "{range}");
        }
    }
}
