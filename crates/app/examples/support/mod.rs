//! Mock data shared by the examples, and the two helpers the real controller needs as well:
//! `highlight` and `split_path`.
#![allow(dead_code)]

use crate::*;
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, StyledText, VecModel,
};
use std::rc::Rc;

/// Colour for matches: `Theme.text-accent`, or `None` in a Windows contrast theme, where no single colour
/// is readable on both the plain and the selected row; matches are then bold and underlined.
pub type Hit = Option<Color>;

/// Marks the matched byte ranges `(start, end)` of a file name in colour and bold. `hits` must be sorted, disjoint
/// and on character boundaries. Everything Markdown could interpret is escaped.
pub fn highlight(name: &str, hits: &[(usize, usize)], color: Hit) -> StyledText {
    if hits.is_empty() && name.is_ascii() {
        return StyledText::from_plain_text(name);
    }
    fn escape(out: &mut String, text: &str) {
        for c in text.chars() {
            match c {
                // Leading or repeated spaces would be dropped or start a code block.
                ' ' => out.push('\u{a0}'),
                c if c.is_ascii_punctuation() => {
                    out.push('\\');
                    out.push(c);
                }
                c if c.is_control() => out.push('\u{fffd}'),
                c => out.push(c),
            }
        }
    }
    let mut md = String::with_capacity(name.len() * 2 + hits.len() * 40);
    let (open, close) = match color {
        Some(c) => (format!("<font color=\"#{:02x}{:02x}{:02x}\">", c.red(), c.green(), c.blue()), "</font>"),
        None => ("<u>".into(), "</u>"),
    };
    // Windows shows names left to right whatever their first letter is.
    if !name.is_ascii() {
        md.push('\u{200e}');
    }
    let mut at = 0;
    for &(from, to) in hits {
        escape(&mut md, &name[at..from]);
        let text = &name[from..to];
        // `**` only counts next to a letter or digit, so punctuation at the edges stays regular.
        let bold = text.trim_matches(|c: char| !c.is_alphanumeric());
        md.push_str(&open);
        if bold.is_empty() {
            escape(&mut md, text);
        } else {
            let start = text.find(bold).unwrap_or(0);
            escape(&mut md, &text[..start]);
            md.push_str("**");
            escape(&mut md, bold);
            md.push_str("**");
            escape(&mut md, &text[start + bold.len()..]);
        }
        md.push_str(close);
        at = to;
    }
    escape(&mut md, &name[at..]);
    StyledText::from_markdown(&md).unwrap_or_else(|_| StyledText::from_plain_text(name))
}

/// `C:\Users\me\Documents` -> (`C:\Users\me`, `\Documents`): the head may be elided, the tail not.
pub fn split_path(folder: &str) -> (&str, &str) {
    match folder.trim_end_matches('\\').rfind('\\') {
        Some(i) if i > 2 => folder.split_at(i),
        _ => ("", folder),
    }
}

pub fn find(name: &str, query: &str) -> Vec<(usize, usize)> {
    let lower = name.to_ascii_lowercase();
    let mut hits: Vec<(usize, usize)> = query
        .split_whitespace()
        .filter_map(|w| lower.find(&w.to_ascii_lowercase()).map(|i| (i, i + w.len())))
        .collect();
    hits.sort();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for h in hits {
        match out.last_mut() {
            Some(last) if h.0 <= last.1 => last.1 = last.1.max(h.1),
            _ => out.push(h),
        }
    }
    out
}

/// Stand-ins for shell icons, drawn at 64 px: a folder, or a sheet with a coloured label.
pub fn icon(kind: RowKind, name: &str) -> Image {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let band: [u8; 3] = match ext.as_str() {
        "pdf" => [208, 60, 48],
        "docx" | "doc" => [43, 98, 190],
        "xlsx" | "csv" => [33, 132, 84],
        "pptx" => [204, 92, 40],
        "png" | "jpg" | "psd" | "fig" => [126, 87, 194],
        "mp4" | "mov" => [190, 60, 120],
        "zip" => [170, 134, 60],
        _ => [120, 132, 148],
    };
    if matches!(kind, RowKind::Command | RowKind::Web | RowKind::Calculator) {
        return Image::default();
    }
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(64, 64);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % 64) as i32, (i / 64) as i32);
        let inside = |x0: i32, y0: i32, x1: i32, y1: i32, r: i32| {
            if x < x0 || x >= x1 || y < y0 || y >= y1 {
                return false;
            }
            let dx = (x0 + r - x).max(x - (x1 - 1 - r)).max(0);
            let dy = (y0 + r - y).max(y - (y1 - 1 - r)).max(0);
            dx * dx + dy * dy <= r * r
        };
        let c: Option<[u8; 3]> = match kind {
            RowKind::Folder if inside(6, 20, 58, 52, 4) => Some([247, 205, 104]),
            RowKind::Folder if inside(6, 12, 30, 30, 4) => Some([222, 168, 58]),
            RowKind::App if inside(18, 18, 46, 46, 6) => Some([255, 255, 255]),
            RowKind::App if inside(8, 8, 56, 56, 12) => {
                let h = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
                Some([[62, 118, 204], [38, 142, 130], [198, 88, 62], [118, 92, 196]][(h % 4) as usize])
            }
            RowKind::File if inside(14, 34, 50, 48, 0) => Some(band),
            RowKind::File if inside(12, 5, 52, 59, 4) => {
                Some(if inside(14, 7, 50, 57, 3) { [250, 251, 252] } else { [176, 184, 194] })
            }
            _ => None,
        };
        if let Some([r, g, b]) = c {
            *px = Rgba8Pixel { r, g, b, a: 255 };
        }
    }
    Image::from_rgba8(buf)
}

pub fn row(kind: RowKind, name: &str, folder: &str, query: &str, hit: Hit) -> ResultRow {
    let (head, tail) =
        if matches!(kind, RowKind::File | RowKind::Folder) { split_path(folder) } else { (folder, "") };
    ResultRow {
        kind,
        title: highlight(name, &find(name, query), hit),
        name: name.into(),
        path_head: head.into(),
        path_tail: tail.into(),
        icon: icon(kind, name),
        ..Default::default()
    }
}

/// Puts headings on rows. `parts` is (heading, number of rows).
pub fn sectioned(mut rows: Vec<ResultRow>, parts: &[(&str, usize)]) -> Vec<ResultRow> {
    let mut at = 0;
    for (n, (title, count)) in parts.iter().enumerate() {
        for r in rows.iter_mut().skip(at).take(*count) {
            r.sections_above = n as i32 + 1;
        }
        if let Some(r) = rows.get_mut(at) {
            r.section = (*title).into();
        }
        at += count;
    }
    rows
}

pub fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(v)))
}

pub const FILES: &[(RowKind, &str, &str, &str, &str)] = &[
    (RowKind::Folder, "Reports", r"D:\Clients\Northwind", "", "Today 09:12"),
    (RowKind::File, "Quarterly report Q3.docx", r"D:\Clients\Northwind\Reports", "1.8 MB", "Today 08:47"),
    (RowKind::File, "report-template.xlsx", r"C:\Users\sam\Documents\Templates", "212 KB", "Yesterday 17:20"),
    (
        RowKind::File,
        "Annual report 2025 (final).pdf",
        r"D:\Archive\2025\Finance\Published",
        "6.4 MB",
        "12 Dec 2026",
    ),
    (RowKind::File, "crash_report.log", r"C:\ProgramData\Fynder\logs", "48 KB", "11 Dec 2026"),
    (
        RowKind::File,
        "Expense report November.pdf",
        r"C:\Users\sam\OneDrive\Admin\Expenses",
        "390 KB",
        "2 Dec 2026",
    ),
    (RowKind::Folder, "bug-reports", r"D:\Projects\tracker\docs", "", "28 Nov 2026"),
    (RowKind::File, "report_generator.rs", r"D:\Projects\tracker\crates\export\src", "14 KB", "27 Nov 2026"),
    (RowKind::File, "Weather report intro.mp4", r"E:\Media\Footage\2024\Studio", "318 MB", "3 Oct 2026"),
    (RowKind::File, "reporting-line.pptx", r"C:\Users\sam\Documents\People", "2.1 MB", "19 Sep 2026"),
    (RowKind::File, "photo report cover.png", r"E:\Media\Design\Covers", "3.3 MB", "2 Sep 2026"),
    (RowKind::File, "old reports.zip", r"D:\Archive", "88 MB", "14 Jan 2025"),
];

pub fn files(query: &str, hit: Hit, n: usize) -> Vec<ResultRow> {
    FILES.iter().take(n).map(|f| row(f.0, f.1, f.2, query, hit)).collect()
}

pub fn suggestions(hit: Hit) -> Vec<ResultRow> {
    let r = |k, n, p| row(k, n, p, "", hit);
    sectioned(
        vec![
            r(RowKind::Folder, "Northwind", r"D:\Clients"),
            r(RowKind::File, "Budget 2027.xlsx", r"C:\Users\sam\Documents\Finance"),
            r(RowKind::File, "Quarterly report Q3.docx", r"D:\Clients\Northwind\Reports"),
            r(RowKind::File, "wireframes.fig", r"D:\Projects\tracker\design"),
            r(RowKind::Folder, "Downloads", r"C:\Users\sam"),
            r(RowKind::App, "Visual Studio Code", "App"),
            r(RowKind::App, "Windows Terminal", "App"),
        ],
        &[("Favorites", 2), ("Recent", 3), ("Apps", 2)],
    )
}

pub fn actions() -> Vec<ActionItem> {
    let a = |id: &str, label: &str, icon, shortcut: &str| ActionItem {
        id: id.into(),
        label: label.into(),
        icon,
        shortcut: shortcut.into(),
        ..Default::default()
    };
    vec![
        a("open", "Open", IconName::Open, "Enter"),
        a("reveal", "Show in folder", IconName::Folder, "Ctrl+Enter"),
        a("open-with", "Open with", IconName::App, ""),
        ActionItem { divider: true, ..a("copy", "Copy file", IconName::Copy, "") },
        a("copy-path", "Copy path", IconName::Copy, ""),
        a("terminal", "Terminal here", IconName::Terminal, ""),
        a("favorite", "Add to favorites", IconName::Star, ""),
        ActionItem { divider: true, danger: true, ..a("delete", "Move to recycle bin", IconName::Trash, "") },
    ]
}

pub fn preview() -> Preview {
    // A plausible page thumbnail: paper with text lines and a chart.
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(240, 300);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % 240) as i32, (i / 240) as i32);
        let line = (24..200).contains(&x) && y > 70 && y < 150 && y % 12 < 4 && x < 200 - (y * 37 % 60);
        let title = (24..150).contains(&x) && (28..40).contains(&y);
        let bar = y > 170
            && y < 270
            && x > 24
            && (x - 24) % 36 < 24
            && x < 200
            && 270 - y < 30 + ((x - 24) / 36) * 14;
        let v = if title {
            [40, 48, 60]
        } else if line {
            [196, 202, 210]
        } else if bar {
            [59, 110, 245]
        } else {
            [255, 255, 255]
        };
        *px = Rgba8Pixel { r: v[0], g: v[1], b: v[2], a: 255 };
    }
    let f = |l: &str, v: &str| Fact { label: l.into(), value: v.into() };
    Preview {
        name: "Quarterly report Q3.docx".into(),
        kind: "Word document".into(),
        image: Image::from_rgba8(buf),
        text: Default::default(),
        facts: model(vec![
            f("Size", "1.8 MB"),
            f("Modified", "Today 08:47"),
            f("Created", "14 Oct 2026"),
            f("Folder", r"D:\Clients\Northwind\Reports"),
        ]),
    }
}

pub fn ready() -> Status {
    Status { kind: StatusKind::Ready, text: "1,284,310 items".into(), progress: -1.0 }
}
pub fn busy() -> Status {
    Status { kind: StatusKind::Busy, text: "Indexing D: 412,880 items".into(), progress: 0.42 }
}

fn deep_row(n: usize, query: &str, hit: Hit, selected: bool) -> DeepRow {
    let f = &FILES[n % FILES.len()];
    let name = if n < FILES.len() { f.1.to_string() } else { f.1.replacen('.', &format!(" {}.", n), 1) };
    let (head, tail) = split_path(f.2);
    let ext = f.1.rsplit('.').next().unwrap_or("");
    let kind = match ext {
        _ if f.0 == RowKind::Folder => "Folder",
        "docx" => "Word document",
        "xlsx" => "Excel workbook",
        "pdf" => "PDF document",
        "log" => "Log file",
        "rs" => "Rust source",
        "mp4" => "MP4 video",
        "pptx" => "PowerPoint file",
        "png" => "PNG image",
        _ => "ZIP archive",
    };
    DeepRow {
        kind: f.0,
        title: highlight(&name, &find(&name, query), hit),
        name: name.into(),
        folder_head: head.into(),
        folder_tail: tail.into(),
        icon: ICONS.with(|c| c[n % FILES.len()].clone()),
        size: f.3.into(),
        modified: f.4.into(),
        r#type: kind.into(),
        selected,
    }
}
thread_local! {
    static ICONS: Vec<Image> = FILES.iter().map(|f| icon(f.0, f.1)).collect();
}

/// Builds rows on demand, as the real table model will.
pub struct LazyRows {
    pub count: usize,
    pub query: String,
    pub hit: Hit,
    pub selected: std::cell::RefCell<std::collections::BTreeSet<usize>>,
    pub notify: slint::ModelNotify,
    pub reads: std::cell::Cell<usize>,
}
impl LazyRows {
    pub fn new(count: usize, query: &str, hit: Hit, selected: &[usize]) -> Rc<Self> {
        Rc::new(Self {
            count,
            query: query.into(),
            hit,
            selected: std::cell::RefCell::new(selected.iter().copied().collect()),
            notify: Default::default(),
            reads: Default::default(),
        })
    }
}
impl Model for LazyRows {
    type Data = DeepRow;
    fn row_count(&self) -> usize {
        self.count
    }
    fn row_data(&self, row: usize) -> Option<DeepRow> {
        self.reads.set(self.reads.get() + 1);
        (row < self.count)
            .then(|| deep_row(row, &self.query, self.hit, self.selected.borrow().contains(&row)))
    }
    fn model_tracker(&self) -> &dyn slint::ModelTracker {
        &self.notify
    }
}

pub fn rename_prompt() -> Prompt {
    Prompt { title: "Rename".into(), confirm: "Rename".into(), input: true, ..Default::default() }
}
pub fn delete_prompt() -> Prompt {
    Prompt {
        title: "Move 3 items to the recycle bin?".into(),
        detail: "Quarterly report Q3.docx, report-template.xlsx and 1 more".into(),
        confirm: "Move to recycle bin".into(),
        danger: true,
        input: false,
    }
}

pub fn filters() -> ModelRc<Filter> {
    let f = |l: &str, custom| Filter { label: l.into(), custom };
    model(vec![
        f("All", false),
        f("Folders", false),
        f("Documents", false),
        f("Pictures", false),
        f("Video", false),
        f("Audio", false),
        f("Apps", false),
        f("Invoices", true),
    ])
}

pub fn fill_settings(w: &SettingsWindow) {
    w.set_settings(SettingsData {
        start_with_windows: true,
        double_ctrl: true,
        double_ctrl_again_deep: true,
        pause_in_fullscreen: true,
        close_on_blur: true,
        fuzzy: true,
        search_apps: true,
        calculator: true,
        show_suggestions: true,
        type_to_search: true,
        type_in_dialogs: true,
        auto_quick_switch: true,
        bar_rows: 1,
        text_size: 1,
        remember_history: true,
        ..Default::default()
    });
    let v = |name: &str, detail: &str, state, progress| VolumeRow {
        name: name.into(),
        detail: detail.into(),
        state,
        progress,
    };
    w.set_volumes(model(vec![
        v("Windows (C:)", "NTFS, 871,430 items, up to date", VolumeState::Ready, -1.0),
        v("Work (D:)", "NTFS, scanning, 412,880 items so far", VolumeState::Scanning, 0.42),
        v("Media (E:)", "NTFS, 96,204 items, paused", VolumeState::Paused, -1.0),
        v(r"\\nas\shared", "Offline, showing 40,118 known items", VolumeState::Offline, -1.0),
        v("USB (F:)", "exFAT, not indexed", VolumeState::Off, -1.0),
    ]));
    w.set_extra_folders(model(vec![r"\\nas\shared\Clients".into()]));
    w.set_exclusions(model(vec!["node_modules".into(), "$RECYCLE.BIN".into(), r"C:\Windows\WinSxS".into()]));
    w.set_excluded_programs(model(vec!["totalcmd64.exe".into()]));
    let h = |label: &str, detail: &str, keys: &str, problem: &str| HotkeyRow {
        label: label.into(),
        detail: detail.into(),
        keys: keys.into(),
        problem: problem.into(),
    };
    w.set_hotkeys(model(vec![
        h("Open Fynder", "Works everywhere. The double tap on Ctrl is on the General page.", "Alt+Space", ""),
        h("Open deep search", "", "Ctrl+Shift+F", "Used by another program"),
        h("Quick Switch", "In Open and Save dialogs: go to the Explorer folder.", "Ctrl+G", ""),
        h("Search in this folder", "Opens the launcher limited to the folder in Explorer.", "", ""),
    ]));
    let k = |keyword: &str, name: &str, target: &str, web| KeywordRow {
        keyword: keyword.into(),
        name: name.into(),
        target: target.into(),
        web,
        enabled: true,
    };
    w.set_keywords(model(vec![
        k("g", "Google", "https://www.google.com/search?q={query}", true),
        k("w", "Wikipedia", "https://en.wikipedia.org/w/index.php?search={query}", true),
        k("maps", "OpenStreetMap", "https://www.openstreetmap.org/search?query={query}", true),
        k("term", "Terminal in folder", "wt.exe -d {query}", false),
    ]));
    w.set_status(ready());
    w.set_version(env!("CARGO_PKG_VERSION").into());
    w.set_data_folder(r"C:\Users\sam\AppData\Local\Fynder".into());
}

/// Globals live once per window, so the theme goes to each of them.
pub fn theme<'a, W>(w: &'a W, dark: bool)
where
    W: ComponentHandle,
    Theme<'a>: slint::Global<'a, W>,
{
    w.global::<Theme>().set_dark(dark);
}
