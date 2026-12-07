//! Live socket: lets agents (via `fg mcp --live`) and scripts drive the open
//! document. Connections are served on background threads; every command is
//! executed on the UI thread by the most recently focused window (its active
//! tab), so changes show up live. One socket serves every window of the app.

use crate::workspace::Windows;
use fg_api::live::{LiveRequest, LiveResponse, socket_path};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::App;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

type Job = (LiveRequest, std::sync::mpsc::Sender<LiveResponse>);

/// Removes the socket file when the app exits.
pub struct SocketGuard(PathBuf);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

pub fn start(cx: &mut App) -> Result<SocketGuard, String> {
    let path = socket_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            return Err("another Freegma instance is already serving agents".into());
        }
        std::fs::remove_file(&path).ok(); // stale socket from a crash
    }
    let listener = UnixListener::bind(&path).map_err(|e| e.to_string())?;
    let (tx, mut rx) = mpsc::unbounded::<Job>();

    std::thread::Builder::new()
        .name("live-accept".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || serve_connection(stream, tx));
            }
        })
        .map_err(|e| e.to_string())?;

    cx.spawn(async move |cx| {
        while let Some((req, reply)) = rx.next().await {
            let id = req.id;
            let result = cx.update(|cx| match Windows::target(cx) {
                Some(w) => w.update(cx, |w, cx| w.execute_remote(req, cx)),
                None => Err("No Freegma window is open".into()),
            });
            reply.send(LiveResponse::from_result(id, result)).ok();
        }
    })
    .detach();
    Ok(SocketGuard(path))
}

fn serve_connection(stream: UnixStream, tx: mpsc::UnboundedSender<Job>) {
    let Ok(read_half) = stream.try_clone() else { return };
    let mut writer = stream;
    for line in BufReader::new(read_half).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<LiveRequest>(&line) {
            Ok(req) => {
                let id = req.id;
                let (rtx, rrx) = std::sync::mpsc::channel();
                if tx.unbounded_send((req, rtx)).is_err() {
                    break;
                }
                rrx.recv().unwrap_or_else(|_| LiveResponse::from_result(id, Err("Freegma is closing".into())))
            }
            Err(e) => LiveResponse::from_result(0, Err(format!("invalid request: {e}"))),
        };
        let Ok(mut out) = serde_json::to_string(&response) else { break };
        out.push('\n');
        if writer.write_all(out.as_bytes()).is_err() {
            break;
        }
    }
}
