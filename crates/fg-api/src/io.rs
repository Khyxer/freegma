//! Import and export commands: `export_nodes`, `import_svg`, `get_css`.

use crate::ApiError;
use crate::commands::*;
use crate::engine::{Tx, run};
use base64::Engine as _;
use fg_model::{ExportFormat, ExportSetting, NodeId, NodeKind};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;

/// Largest side of exported rasters.
const MAX_EXPORT_SIDE: u32 = 8192;

fn export_err(e: impl std::fmt::Display) -> ApiError {
    ApiError::Render(e.to_string())
}

pub(crate) fn export_nodes(tx: &Tx, p: ExportNodesParams) -> Result<Value, ApiError> {
    if p.ids.is_empty() {
        return Err(ApiError::Invalid("ids is empty".into()));
    }
    let mut jobs: Vec<(NodeId, ExportSetting)> = Vec::new();
    for r in &p.ids {
        let id = tx.resolve(r)?;
        let node = tx.doc.node(id)?;
        if node.kind == NodeKind::Document {
            return Err(ApiError::Invalid("export a page or a layer, not the document".into()));
        }
        match p.format {
            Some(format) => {
                let mut s = ExportSetting { format, ..Default::default() };
                s.constraint.value = p.scale.unwrap_or(1.0);
                jobs.push((id, s));
            }
            None if node.props.export_settings.is_empty() => {
                let mut s = ExportSetting::default();
                s.constraint.value = p.scale.unwrap_or(1.0);
                jobs.push((id, s));
            }
            None => jobs.extend(node.props.export_settings.iter().map(|s| (id, s.clone()))),
        }
    }
    let dir = match &p.path {
        Some(path) => {
            let is_dir = path.ends_with('/') || path.ends_with(std::path::MAIN_SEPARATOR) || Path::new(path).is_dir();
            if is_dir || jobs.len() > 1 {
                std::fs::create_dir_all(path).map_err(|e| ApiError::Invalid(format!("can't create folder '{path}': {e}")))?;
                Some(true)
            } else {
                Some(false)
            }
        }
        None => None,
    };
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (id, setting) in jobs {
        let node = tx.doc.node(id)?;
        let name = node.props.name.clone();
        let size = tx.doc.page_bounds(id).map_or((100.0, 100.0), |b| (b.width(), b.height()));
        let scale = setting.scale_for(size.0, size.1);
        let file = fg_render::export::export_file(tx.doc, id, setting.format, scale, MAX_EXPORT_SIDE, None).map_err(export_err)?;
        let mut entry = json!({"id": id.to_string(), "name": name, "format": setting.format.label(), "width": file.width, "height": file.height});
        match (&p.path, dir) {
            (Some(path), Some(is_dir)) => {
                let target = if is_dir {
                    let mut file_name = setting.file_name(&name);
                    let mut n = 2;
                    while !used.insert(file_name.clone()) {
                        file_name = ExportSetting { suffix: format!("{}-{n}", setting.suffix), ..setting.clone() }.file_name(&name);
                        n += 1;
                    }
                    Path::new(path).join(file_name)
                } else {
                    Path::new(path).to_path_buf()
                };
                std::fs::write(&target, &file.bytes).map_err(|e| ApiError::Invalid(format!("can't write '{}': {e}", target.display())))?;
                entry["path"] = target.to_string_lossy().to_string().into();
            }
            _ if setting.format == ExportFormat::Svg => {
                entry["svg"] = String::from_utf8_lossy(&file.bytes).to_string().into();
            }
            _ => {
                entry["base64"] = base64::engine::general_purpose::STANDARD.encode(&file.bytes).into();
            }
        }
        out.push(entry);
    }
    Ok(json!({"exports": out}))
}

pub(crate) fn get_css(tx: &Tx, p: GetCssParams) -> Result<Value, ApiError> {
    let id = tx.resolve(&p.id)?;
    if matches!(tx.doc.node(id)?.kind, NodeKind::Document | NodeKind::Page) {
        return Err(ApiError::Invalid("pick a layer, not a page".into()));
    }
    Ok(Value::String(if p.tailwind.unwrap_or(false) { crate::css::tailwind(tx.doc, id) } else { crate::css::css(tx.doc, id) }))
}

pub(crate) fn import_svg(tx: &mut Tx, p: ImportSvgParams) -> Result<Value, ApiError> {
    let (svg, file_name) = match (&p.svg, &p.path) {
        (Some(s), None) => (s.clone(), None),
        (None, Some(path)) => {
            let text = std::fs::read_to_string(path).map_err(|e| ApiError::Invalid(format!("can't read '{path}': {e}")))?;
            (text, Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()))
        }
        _ => return Err(ApiError::Invalid("give exactly one of \"svg\" or \"path\"".into())),
    };
    let name = p.name.clone().or(file_name).unwrap_or_else(|| "SVG".into());
    let mut spec = crate::svg_import::svg_to_spec(&svg, &name, &mut |bytes| tx.doc.add_image(bytes).ok()).map_err(ApiError::Invalid)?;
    spec.props.x = Some(p.x.unwrap_or(0.0));
    spec.props.y = Some(p.y.unwrap_or(0.0));
    let (w, h) = (spec.props.width, spec.props.height);
    let result = run(tx, Command::CreateNodes(CreateNodesParams { parent: p.parent, index: None, nodes: vec![spec] }))?;
    let root = result["created"].get(0).cloned().unwrap_or(Value::Null);
    let count = count_entries(&root);
    Ok(json!({"id": root["id"], "name": name, "width": w, "height": h, "layers": count}))
}

fn count_entries(v: &Value) -> usize {
    1 + v["children"].as_array().map_or(0, |c| c.iter().map(count_entries).sum())
}
