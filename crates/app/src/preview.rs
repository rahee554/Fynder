//! Preview pane content for the launcher and deep search.
use search_core::CancelToken;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use windows_platform::shell::icons::IconPixels;
use windows_platform::shell::preview::{preview, Info, Preview as Content};

use crate::app::{on_ui, App};
use crate::core::Core;
use crate::overlay::to_image;
use crate::{format, Fact, Preview};
use slint::{ModelRc, VecModel};

const MAX_TEXT: usize = 16 * 1024;

pub fn placeholder(name: &str, kind: &str) -> Preview {
    Preview { name: name.into(), kind: kind.into(), ..Default::default() }
}

/// Everything about the file that can leave the worker thread; images are made on the UI thread.
struct Loaded {
    name: String,
    kind: String,
    text: String,
    image: Option<IconPixels>,
    facts: Vec<(&'static str, String)>,
}

fn load_now(path: &PathBuf) -> Loaded {
    let content = preview(path, MAX_TEXT, false, &CancelToken::never());
    // A remote or cloud file gives no content, and is then not asked for anything else either.
    let read = !matches!(content, Content::None | Content::Info(Info { offline: true, .. }));
    let meta = read.then(|| std::fs::symlink_metadata(path).ok()).flatten();
    let name =
        path.file_name().map_or_else(|| path.to_string_lossy().into(), |n| n.to_string_lossy().into_owned());
    let is_dir = matches!(content, Content::Folder { .. });
    let kind = match (is_dir, path.extension()) {
        (true, _) => "Folder".to_string(),
        (false, Some(e)) => format!("{} file", e.to_string_lossy().to_uppercase()),
        (false, None) => "File".to_string(),
    };
    let mut out = Loaded { name, kind, text: String::new(), image: None, facts: Vec::new() };
    let mut offline = false;
    match content {
        Content::Text { content, truncated, .. } => {
            out.text = content;
            if truncated {
                out.text.push('…');
            }
        }
        Content::Image(pixels) => {
            out.facts.push(("Preview", format!("{} × {}", pixels.width, pixels.height)));
            out.image = Some(pixels);
        }
        Content::Folder { entries, files, dirs } => {
            let lines: Vec<String> = entries
                .iter()
                .map(|e| if e.is_dir { format!("{}\\", e.name) } else { e.name.clone() })
                .collect();
            out.text = lines.join("\n");
            out.facts.push(("Folders", format::count(dirs)));
            out.facts.push(("Files", format::count(files)));
        }
        Content::Info(Info { offline: true, .. }) => offline = true,
        Content::Info(_) | Content::None => {}
    }
    if offline {
        out.text = "Not on this PC. Opening it may download it.".into();
        return out;
    }
    if let Some(meta) = meta {
        if !is_dir {
            out.facts.push(("Size", format::size(meta.len())));
        }
        let seconds = |t: std::io::Result<std::time::SystemTime>| {
            t.ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
        };
        if let Some(t) = seconds(meta.modified()) {
            out.facts.push(("Modified", format::time(t, format::now())));
        }
        if let Some(t) = seconds(meta.created()) {
            out.facts.push(("Created", format::time(t, format::now())));
        }
    }
    out
}

/// Reads the preview on a worker thread and hands it over on the UI thread.
pub fn load(core: &Arc<Core>, path: PathBuf, done: impl FnOnce(&Rc<App>, Preview) + Send + 'static) {
    core.run("preview", move || {
        let l = load_now(&path);
        on_ui(move |app| {
            let facts: Vec<Fact> = l
                .facts
                .into_iter()
                .map(|(label, value)| Fact { label: label.into(), value: value.into() })
                .collect();
            let preview = Preview {
                name: l.name.into(),
                kind: l.kind.into(),
                image: l.image.as_ref().map(to_image).unwrap_or_default(),
                text: l.text.into(),
                facts: ModelRc::new(VecModel::from(facts)),
            };
            done(app, preview);
        });
    });
}
