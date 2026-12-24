/*
 * KYB (Know Your Business) — local journal embedding daemon
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/kyb
 * SPDX-License-Identifier: MIT
 */

//! A private Unix socket per user and model. One request per connection. The
//! daemon never opens Git or SQLite. Its lifetime lock survives stale sockets.

use super::vectors::{self, Request, Response};
use crate::embed::{self, Embedder};
use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{sleep, timeout};

const MAX_FRAME: usize = 1024 * 1024;
fn idle() -> Duration {
    let secs = std::env::var("KYB_JOURNAL_IDLE_SECS").ok().and_then(|v| v.parse::<u32>().ok()).filter(|s| *s > 0).unwrap_or(300);
    Duration::from_secs(secs.into())
}

fn effective_uid() -> u32 {
    extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid takes no arguments, cannot fail and touches no memory of ours
    unsafe { geteuid() }
}

/// Stat only on the hot path. The daemon computes the actual model fingerprint
/// once. A replacement file gets its own socket even if its mtime was preserved.
fn socket(dir: &Path) -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is unset")?);
    ensure!(home.is_absolute(), "absolute HOME required");
    let mut root = home.join(".cache/kyb-vectors");
    // the process's own user, not whoever owns HOME: a privileged run that kept another
    // user's HOME must not talk to a socket that user could have planted
    let uid = effective_uid();
    ensure!(fs::metadata(&home)?.uid() == uid, "HOME belongs to another user");
    if root.as_os_str().len() + 28 >= 104 {
        // macOS limits sun_path to 104 bytes. Keep the short alternative
        // private and reject a pre-existing link or another user's directory.
        let digest = format!("{:x}", Sha256::digest(home.as_os_str().as_encoded_bytes()));
        root = PathBuf::from(format!("/tmp/kyb-{uid}-{}", &digest[..20]));
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
    let meta = fs::symlink_metadata(&root)?;
    ensure!(meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == uid, "unsafe socket directory");
    let mut key = Sha256::new();
    key.update(b"kyb-v3-journal-profiles");
    key.update(env!("CARGO_PKG_VERSION"));
    key.update(dir.as_os_str().as_encoded_bytes());
    for name in ["model.onnx", "tokenizer.json"] {
        let m = fs::metadata(dir.join(name))?;
        key.update(m.dev().to_le_bytes());
        key.update(m.ino().to_le_bytes());
        key.update(m.ctime().to_le_bytes());
        key.update(m.ctime_nsec().to_le_bytes());
    }
    let hash = format!("{:x}", key.finalize());
    Ok(root.join(format!("{}.sock", &hash[..20])))
}

fn lock(p: &Path) -> Result<Option<File>> {
    let file = OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(p)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

async fn write(stream: &mut UnixStream, data: &[u8]) -> Result<()> {
    ensure!(data.len() <= MAX_FRAME, "embedding message too large");
    stream.write_u32(data.len() as u32).await?;
    stream.write_all(data).await?;
    Ok(())
}

async fn read(stream: &mut UnixStream) -> Result<Vec<u8>> {
    let len = stream.read_u32().await? as usize;
    ensure!((1..=MAX_FRAME).contains(&len), "bad embedding message length");
    let mut buf = vec![0; len];
    stream.read_exact(&mut buf).await?;
    Ok(buf)
}

fn launch(dir: &Path) -> Result<std::process::Child> {
    // Keep credentials, Git variables and the hook's file descriptors out of
    // the long-lived process. It does not depend on the initiating checkout.
    let mut cmd = Command::new(super::install::own_exe()?);
    cmd.args(["journal", "embed-daemon"])
        .current_dir("/")
        .process_group(0)
        .env_clear()
        .env("HOME", std::env::var_os("HOME").context("HOME")?)
        .env("KYB_JOURNAL_MODEL", dir)
        .env("TOKIO_WORKER_THREADS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in ["KYB_EMBED_THREADS", "KYB_JOURNAL_IDLE_SECS"] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    Ok(cmd.spawn()?)
}

// A timeout may interrupt startup before the socket opens. Reap in that
// case too, particularly when the caller is a long-lived MCP process.
struct Startup(Option<std::process::Child>);

impl Drop for Startup {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = std::thread::Builder::new().spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

async fn connect(path: &Path, dir: &Path) -> Result<UnixStream> {
    if let Ok(s) = UnixStream::connect(path).await {
        return Ok(s);
    }
    let mut starting = None;
    let mut child = Startup(None);
    loop {
        if starting.is_none() {
            starting = lock(&path.with_extension("start"))?;
            if starting.is_some() {
                if let Ok(s) = UnixStream::connect(path).await {
                    return Ok(s);
                }
                child.0 = Some(launch(dir)?);
            }
        }
        sleep(Duration::from_millis(10)).await;
        if let Ok(s) = UnixStream::connect(path).await {
            return Ok(s);
        }
        if let Some(c) = &mut child.0 {
            match c.try_wait()? {
                // The previous daemon is on its way out: its socket is gone, its lock is not.
                Some(status) if status.success() => {
                    sleep(Duration::from_millis(50)).await;
                    child.0 = Some(launch(dir)?);
                }
                Some(_) => bail!("embedding daemon did not start"),
                None => {}
            }
        }
    }
}

/// A single deadline includes startup, queueing, inference and the reply.
pub(super) fn request(dir: &Path, req: Request, until: Instant) -> Result<Response> {
    let path = socket(dir)?;
    let remaining = until.checked_duration_since(Instant::now()).context("embedding deadline")?;
    let deadline = (SystemTime::now() + remaining).duration_since(UNIX_EPOCH)?.as_millis() as u64;
    let body = serde_json::to_vec(&(deadline, req))?;
    let handle = tokio::runtime::Handle::try_current()?;
    tokio::task::block_in_place(|| {
        handle.block_on(async {
            timeout(remaining, async {
                let mut stream = connect(&path, dir).await?;
                write(&mut stream, &body).await?;
                let response = serde_json::from_slice(&read(&mut stream).await?)?;
                ensure!(socket(dir)? == path, "model changed during inference");
                Ok(response)
            })
            .await?
        })
    })
}

async fn serve(dir: PathBuf) -> Result<()> {
    let path = socket(&dir)?;
    let Some(_owner) = lock(&path.with_extension("lock"))? else { return Ok(()) };
    if let Ok(m) = fs::symlink_metadata(&path) {
        ensure!(m.file_type().is_socket(), "expected a Unix socket");
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    let half = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(4);
    let (mut model, stamp) = Embedder::load_journal(&dir, embed::intra_threads(half.clamp(4, 16)))?;
    ensure!(socket(&dir)? == path, "model changed during startup");
    let idle = idle();
    while let Ok(accepted) = timeout(idle, listener.accept()).await {
        let (mut stream, _) = accepted?;
        // Bad or abandoned connections affect only this request.
        let Ok(Ok(body)) = timeout(Duration::from_secs(1), read(&mut stream)).await else { continue };
        let Ok((expires, req)) = serde_json::from_slice::<(u64, Request)>(&body) else { continue };
        if SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() >= u128::from(expires) || matches!(stream.try_read(&mut [0]), Ok(0)) {
            continue;
        }
        let Ok(answer) = vectors::compute(&mut model, req) else { continue };
        let reply = serde_json::to_vec(&Response { stamp: stamp.clone(), answer })?;
        let _ = timeout(Duration::from_secs(1), write(&mut stream, &reply)).await;
    }
    fs::remove_file(&path)?;
    Ok(())
}

pub(super) fn run() -> Result<()> {
    let dir = vectors::model_dir().context("no journal model")?;
    let handle = tokio::runtime::Handle::try_current()?;
    tokio::task::block_in_place(|| handle.block_on(serve(dir)))
}
