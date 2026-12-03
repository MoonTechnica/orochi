//! The two things serve-sim's helper is spoken to with, hand-written so a swipe is one
//! connection and no new dependency is carried: an HTTP GET (the accessibility tree) and a
//! WebSocket client that only sends (touches and buttons).
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

/// `http://127.0.0.1:3100/...` or `ws://...` -> (host:port, path). Only loopback is ever
/// spoken to: the helper has no sign-in of its own.
pub fn split(url: &str) -> Result<(SocketAddr, String)> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("ws://"))
        .with_context(|| format!("not a local address: {url}"))?;
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let address: SocketAddr = authority
        .replace("localhost", "127.0.0.1")
        .parse()
        .with_context(|| format!("not an address: {authority}"))?;
    if !address.ip().is_loopback() {
        bail!("the simulator helper is only spoken to on this machine");
    }
    Ok((address, format!("/{path}")))
}

fn connect(address: SocketAddr, timeout: Duration) -> Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

/// The body of a GET (`HTTP/1.0`, so it is neither chunked nor kept alive).
pub fn get(url: &str, timeout: Duration) -> Result<String> {
    let (address, path) = split(url)?;
    let mut stream = connect(address, timeout)?;
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: {address}\r\nAccept: application/json\r\n\r\n"
    )?;
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                bytes.extend_from_slice(&chunk[..n]);
                if bytes.len() > 8 * 1024 * 1024 {
                    bail!("the answer is too large");
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                bail!("no answer within {}s", timeout.as_secs())
            }
            Err(error) => return Err(error.into()),
        }
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").context("not an HTTP answer")?;
    let status = head.lines().next().unwrap_or("");
    if !status.contains(" 200") {
        bail!("{status}: {}", crate::context::bounded(body.trim(), 300));
    }
    Ok(body.to_owned())
}

pub struct Socket {
    stream: TcpStream,
}

impl Socket {
    pub fn open(url: &str, timeout: Duration) -> Result<Self> {
        let (address, path) = split(url)?;
        let mut stream = connect(address, timeout)?;
        let key = base64::engine::general_purpose::STANDARD.encode(uuid::Uuid::new_v4().as_bytes());
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        )?;
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte)? == 0 || head.len() > 8192 {
                bail!("the helper closed the connection");
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head);
        if !head.starts_with("HTTP/1.1 101") {
            bail!(
                "the helper refused the connection: {}",
                head.lines().next().unwrap_or("")
            );
        }
        Ok(Self { stream })
    }

    /// One binary message: a kind byte, then JSON.
    pub fn send(&mut self, kind: u8, json: &serde_json::Value) -> Result<()> {
        let mut payload = vec![kind];
        payload.extend_from_slice(json.to_string().as_bytes());
        let mask: [u8; 4] = uuid::Uuid::new_v4().as_bytes()[..4].try_into()?;
        let mut frame = vec![0x82u8];
        match payload.len() {
            n if n < 126 => frame.push(0x80 | n as u8),
            n if n <= u16::MAX as usize => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&frame)?;
        Ok(())
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // A close frame, masked as a client's must be; the helper is not waited for.
        let _ = self.stream.write_all(&[0x88, 0x80, 0, 0, 0, 0]);
    }
}

/// The helper's screen stream (`multipart/x-mixed-replace`, each part a JPEG with its
/// `Content-Length`), read one picture at a time.
pub struct Mjpeg {
    reader: std::io::BufReader<TcpStream>,
}

impl Mjpeg {
    pub fn open(url: &str, timeout: Duration) -> Result<Self> {
        let (address, path) = split(url)?;
        let mut stream = connect(address, timeout)?;
        write!(
            stream,
            "GET {path} HTTP/1.0\r\nHost: {address}\r\nAccept: multipart/x-mixed-replace\r\n\r\n"
        )?;
        let mut reader = std::io::BufReader::new(stream);
        let mut status = String::new();
        std::io::BufRead::read_line(&mut reader, &mut status)?;
        if !status.contains(" 200") {
            bail!("the helper has no stream: {}", status.trim());
        }
        loop {
            let mut line = String::new();
            if std::io::BufRead::read_line(&mut reader, &mut line)? == 0 {
                bail!("the stream ended before it began");
            }
            if line.trim().is_empty() {
                break;
            }
        }
        Ok(Self { reader })
    }

    /// The next picture. A part that is not a JPEG of a sensible size ends the stream.
    pub fn next_frame(&mut self) -> Result<Vec<u8>> {
        let mut length = None;
        loop {
            let mut line = String::new();
            if std::io::BufRead::read_line(&mut self.reader, &mut line)? == 0 {
                bail!("the stream ended");
            }
            let line = line.trim();
            if line.is_empty() {
                if length.is_some() {
                    break;
                }
                continue;
            }
            if let Some(value) = line
                .to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(str::trim)
            {
                length = value.parse::<usize>().ok();
            }
        }
        let length = length.context("a part with no length")?;
        if !(4..=16 * 1024 * 1024).contains(&length) {
            bail!("a picture of {length} bytes");
        }
        let mut jpeg = vec![0u8; length];
        self.reader.read_exact(&mut jpeg)?;
        if !jpeg.starts_with(&[0xff, 0xd8]) {
            bail!("a part that is not a JPEG");
        }
        Ok(jpeg)
    }
}
