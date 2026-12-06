//! Live protocol: how external processes (the MCP server, scripts) drive a
//! running Freegma app. Newline-delimited JSON over a local Unix socket.
//!
//! Request:  `{"id": 1, "author": "agent:claude", "command": {"command": "get_tree"}}`
//! Response: `{"id": 1, "ok": true, "result": ...}`
//!           `{"id": 1, "ok": true, "image": {"png_base64": "...", "width": 10, "height": 10}}`
//!           `{"id": 1, "ok": false, "error": "..."}`

use crate::{Command, Response};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// Where a running app listens.
pub fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("freegma-{}", whoami())));
    base.join("freegma").join("live.sock")
}

fn whoami() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".into())
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LiveRequest {
    pub id: u64,
    pub author: String,
    pub command: Command,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LiveImage {
    pub png_base64: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LiveResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<LiveImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl LiveResponse {
    pub fn from_result(id: u64, r: Result<Response, String>) -> Self {
        match r {
            Ok(Response::Json(v)) => Self { id, ok: true, result: Some(v), image: None, error: None },
            Ok(Response::Image { png, width, height }) => Self {
                id,
                ok: true,
                result: None,
                image: Some(LiveImage { png_base64: base64::engine::general_purpose::STANDARD.encode(png), width, height }),
                error: None,
            },
            Err(e) => Self { id, ok: false, result: None, image: None, error: Some(e) },
        }
    }

    pub fn into_result(self) -> Result<Response, String> {
        if !self.ok {
            return Err(self.error.unwrap_or_else(|| "unknown error".into()));
        }
        if let Some(img) = self.image {
            let png = base64::engine::general_purpose::STANDARD.decode(img.png_base64).map_err(|e| e.to_string())?;
            return Ok(Response::Image { png, width: img.width, height: img.height });
        }
        Ok(Response::Json(self.result.unwrap_or(Value::Null)))
    }
}

/// Blocking client for a running app.
pub struct LiveClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}

impl LiveClient {
    pub fn connect() -> std::io::Result<Self> {
        let stream = UnixStream::connect(socket_path())?;
        Ok(Self { reader: BufReader::new(stream.try_clone()?), writer: stream, next_id: 1 })
    }

    pub fn execute(&mut self, command: Command, author: &str) -> std::io::Result<Result<Response, String>> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_string(&LiveRequest { id, author: author.to_string(), command })?;
        line.push('\n');
        self.writer.write_all(line.as_bytes())?;
        let mut buf = String::new();
        if self.reader.read_line(&mut buf)? == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "Freegma closed the connection"));
        }
        let resp: LiveResponse = serde_json::from_str(&buf)?;
        Ok(resp.into_result())
    }
}
