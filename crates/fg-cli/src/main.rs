//! `fg`: Freegma from the command line, without the editor.
//!
//!   fg mcp --file <doc.fgm>        MCP server (stdio) editing a file headlessly
//!   fg mcp --live                  MCP server (stdio) driving the running app
//!   fg exec <doc.fgm> '<json>'     run one API command on a file, print the result
//!   fg exec --live '<json>'        run one API command on the running app
//!   fg render <doc.fgm> <out.png|jpg|svg|pdf> [--node <id>] [--scale <s>]
//!   fg stress <doc.fgm> <count>    create a document with <count> shapes

use anyhow::{Context, bail};
use fg_api::{Command, Response};
use fg_mcp::{Backend, Headless};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

const USAGE: &str = "usage:
  fg mcp --file <doc.fgm> | fg mcp --live
  fg exec <doc.fgm> '<command json>' | fg exec --live '<command json>'
  fg render <doc.fgm> <out.png|jpg|svg|pdf> [--node <id>] [--scale <s>]
  fg stress <doc.fgm> <count>";

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn backend(target: &str) -> anyhow::Result<Arc<dyn Backend>> {
    Ok(if target == "--live" { Arc::new(fg_mcp::Live::new()) } else { Arc::new(Headless::open(Path::new(target))?) })
}

fn print_response(r: Response, png_out: Option<&str>) -> anyhow::Result<()> {
    match r {
        Response::Json(serde_json::Value::String(s)) => print!("{s}"),
        Response::Json(v) => println!("{}", serde_json::to_string_pretty(&v)?),
        Response::Image { png, width, height } => {
            let out = png_out.unwrap_or("render.png");
            std::fs::write(out, png)?;
            println!("{out}: {width}x{height}");
        }
    }
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("mcp") => {
            let target = if args.iter().any(|a| a == "--live") {
                "--live".to_string()
            } else {
                flag(&args, "--file").context("fg mcp needs --file <doc.fgm> or --live")?.to_string()
            };
            let backend = backend(&target)?;
            tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(fg_mcp::serve_stdio(backend))
        }
        Some("exec") => {
            let target = args.get(1).context(USAGE)?;
            let json = args.get(2).context("missing command json")?;
            let cmd: Command = serde_json::from_str(json).context("invalid command")?;
            let r = backend(target)?.execute(cmd, "cli").map_err(anyhow::Error::msg)?;
            print_response(r, flag(&args, "--out"))
        }
        Some("render") => {
            let file = args.get(1).context(USAGE)?;
            let out = args.get(2).context(USAGE)?;
            let ext = Path::new(out).extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
            if matches!(ext.as_str(), "svg" | "pdf" | "jpg" | "jpeg") {
                // Other formats go through export_nodes: the page (or --node), written to the file.
                let b = backend(file)?;
                let id = match flag(&args, "--node") {
                    Some(n) => n.to_string(),
                    None => match b.execute(serde_json::from_value(json!({"command": "get_document"}))?, "cli").map_err(anyhow::Error::msg)? {
                        Response::Json(v) => v["current_page"].as_str().context("document has no page")?.to_string(),
                        _ => bail!("unexpected response"),
                    },
                };
                let format = match ext.as_str() {
                    "svg" => "SVG",
                    "pdf" => "PDF",
                    _ => "JPG",
                };
                let abs = std::path::absolute(out)?;
                let mut cmd = json!({"command": "export_nodes", "ids": [id], "format": format, "path": abs});
                if let Some(s) = flag(&args, "--scale") {
                    cmd["scale"] = s.parse::<f64>()?.into();
                }
                let r = b.execute(serde_json::from_value(cmd)?, "cli").map_err(anyhow::Error::msg)?;
                if let Response::Json(v) = r {
                    println!("{out}: {}x{}", v["exports"][0]["width"], v["exports"][0]["height"]);
                }
                return Ok(());
            }
            let mut cmd = json!({"command": "render", "max_dimension": 8192});
            if let Some(n) = flag(&args, "--node") {
                cmd["id"] = n.into();
            }
            if let Some(s) = flag(&args, "--scale") {
                cmd["scale"] = s.parse::<f64>()?.into();
            }
            let r = backend(file)?.execute(serde_json::from_value(cmd)?, "cli").map_err(anyhow::Error::msg)?;
            print_response(r, Some(out))
        }
        Some("stress") => {
            let file = args.get(1).context(USAGE)?;
            let count: usize = args.get(2).context(USAGE)?.parse()?;
            if Path::new(file).exists() {
                bail!("{file} already exists");
            }
            let palette = ["#0D99FF", "#14AE5C", "#FFCD29", "#F24822", "#9747FF", "#E6E6E6", "#667799"];
            let cols = (count as f64).sqrt().ceil() as usize;
            let nodes: Vec<_> = (0..count)
                .map(|i| {
                    let kind = ["RECTANGLE", "RECTANGLE", "ELLIPSE"][i % 3];
                    json!({"type": kind, "name": format!("Shape {}", i + 1),
                        "x": (i % cols) * 40, "y": (i / cols) * 40, "width": 30, "height": 30,
                        "corner_radius": if i % 3 == 1 { 6 } else { 0 },
                        "rotation": if i % 7 == 0 { 15 } else { 0 },
                        "fills": [palette[(i * 7 + i / 3) % palette.len()]]})
                })
                .collect();
            let b = backend(file)?;
            b.execute(serde_json::from_value(json!({"command": "create_nodes", "nodes": nodes}))?, "cli")
                .map_err(anyhow::Error::msg)?;
            println!("{file}: {count} shapes");
            Ok(())
        }
        _ => bail!(USAGE),
    }
}
