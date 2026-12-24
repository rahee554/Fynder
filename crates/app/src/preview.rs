//! Preview pane content for the launcher and deep search.
use parking_lot::Mutex;
use search_core::cancel::{CancelSource, CancelToken};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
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

fn load_now(path: &Path, cancel: &CancelToken) -> Loaded {
    let content = preview(path, MAX_TEXT, false, cancel);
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

type Done = Box<dyn FnOnce(&Rc<App>, Preview) + Send>;

struct Job {
    path: PathBuf,
    cancel: CancelToken,
    done: Done,
}

/// Holding an arrow key asks for many previews: only the newest one is loaded, on one thread that
/// ends when nothing is left to do.
#[derive(Default)]
struct Queue {
    next: Option<Job>,
    running: bool,
    source: CancelSource,
}

static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);

/// Reads the preview on a worker thread and hands it over on the UI thread, unless a newer request
/// came in between.
pub fn load(core: &Arc<Core>, path: PathBuf, done: impl FnOnce(&Rc<App>, Preview) + Send + 'static) {
    let mut queue = QUEUE.lock();
    let cancel = queue.source.next();
    queue.next = Some(Job { path, cancel, done: Box::new(done) });
    if !std::mem::replace(&mut queue.running, true) {
        core.run("preview", work);
    }
}

fn work() {
    loop {
        let job = {
            let mut queue = QUEUE.lock();
            queue.running = queue.next.is_some();
            match queue.next.take() {
                Some(job) => job,
                None => return,
            }
        };
        let l = load_now(&job.path, &job.cancel);
        if job.cancel.is_cancelled() {
            continue;
        }
        let done = job.done;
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
    }
}
