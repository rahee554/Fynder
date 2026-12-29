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

thread_local! {
    /// Scale factor of the window the mock icons are drawn for.
    pub static SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}

/// Stand-ins for shell icons: a folder, an app tile, or a sheet with a coloured label. Drawn in the
/// exact pixel size with 4x4 samples per pixel; `size` is in logical px.
pub fn icon(kind: RowKind, name: &str, size: f32) -> Image {
    if matches!(kind, RowKind::Command | RowKind::Web | RowKind::Calculator | RowKind::Add | RowKind::Drive) {
        return Image::default();
    }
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
    let tile = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) % 4;
    let sample = |x: f32, y: f32| -> Option<[u8; 3]> {
        let inside = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
            let dx = (x0 + r - x).max(x - (x1 - r)).max(0.0);
            let dy = (y0 + r - y).max(y - (y1 - r)).max(0.0);
            x >= x0 && x < x1 && y >= y0 && y < y1 && dx * dx + dy * dy <= r * r
        };
        match kind {
            RowKind::Folder if inside(4.0, 20.0, 60.0, 54.0, 4.0) => Some([247, 205, 104]),
            RowKind::Folder if inside(4.0, 12.0, 30.0, 30.0, 4.0) => Some([222, 168, 58]),
            RowKind::App if inside(20.0, 20.0, 44.0, 44.0, 5.0) => Some([255, 255, 255]),
            RowKind::App if inside(4.0, 4.0, 60.0, 60.0, 12.0) => {
                Some([[62, 118, 204], [38, 142, 130], [198, 88, 62], [118, 92, 196]][tile as usize])
            }
            RowKind::File if inside(12.0, 32.0, 52.0, 48.0, 0.0) => Some(band),
            RowKind::File if inside(12.0, 4.0, 52.0, 60.0, 4.0) => {
                Some(if inside(14.0, 6.0, 50.0, 58.0, 2.0) { [250, 251, 252] } else { [150, 160, 172] })
            }
            _ => None,
        }
    };
    let px = (size * SCALE.get()).round().max(1.0) as u32;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(px, px);
    for (i, out) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % px) as f32, (i as u32 / px) as f32);
        let mut sum = [0u32; 4];
        for n in 0..16 {
            let at = |p: f32, k: u32| (p + (k as f32 + 0.5) / 4.0) * 64.0 / px as f32;
            if let Some(c) = sample(at(x, n % 4), at(y, n / 4)) {
                for k in 0..3 {
                    sum[k] += c[k] as u32;
                }
                sum[3] += 1;
            }
        }
        if let Some(c) = std::num::NonZeroU32::new(sum[3]) {
            *out = Rgba8Pixel {
                r: (sum[0] / c) as u8,
                g: (sum[1] / c) as u8,
                b: (sum[2] / c) as u8,
                a: (sum[3] * 255 / 16) as u8,
            };
        }
    }
    Image::from_rgba8(buf)
}

/// Rows for the Explorer bar have 16 px icons.
pub fn compact(mut rows: Vec<ResultRow>) -> Vec<ResultRow> {
    for r in &mut rows {
        r.icon = icon(r.kind, &r.name, 16.0);
    }
    rows
}

pub fn row(kind: RowKind, name: &str, folder: &str, query: &str, hit: Hit) -> ResultRow {
    let (head, tail) = if matches!(kind, RowKind::File | RowKind::Folder | RowKind::Drive | RowKind::Add) {
        split_path(folder)
    } else {
        (folder, "")
    };
    ResultRow {
        kind,
        title: highlight(name, &find(name, query), hit),
        name: name.into(),
        path_head: head.into(),
        path_tail: tail.into(),
        icon: icon(kind, name, 32.0),
        tickable: matches!(kind, RowKind::File | RowKind::Folder),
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
    (RowKind::File, "Quarterly report Q3.png", r"D:\Clients\Northwind\Reports", "1.8 MB", "Today 08:47"),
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
            r(RowKind::File, "Quarterly report Q3.png", r"D:\Clients\Northwind\Reports"),
            r(RowKind::File, "wireframes.fig", r"D:\Projects\tracker\design"),
            r(RowKind::Folder, "Downloads", r"C:\Users\sam"),
            r(RowKind::Folder, "tracker", r"D:\Projects"),
            r(RowKind::App, "Visual Studio Code", "App"),
            r(RowKind::App, "Windows Terminal", "App"),
        ],
        &[("Favorites", 2), ("Recent files", 2), ("Recent folders", 2), ("Apps", 2)],
    )
}

/// The list behind Ctrl+B for a text.
pub fn places(query: &str, hit: Hit) -> Vec<ResultRow> {
    let r = |k, n, p| row(k, n, p, query, hit);
    match query {
        "d" => sectioned(
            vec![
                r(RowKind::Drive, "Data (D:)", "412 GB free of 1.8 TB"),
                r(RowKind::Drive, "Local disk (C:)", "88 GB free of 476 GB"),
                r(RowKind::Drive, "Media (E:)", "1.1 TB free of 3.6 TB"),
                r(RowKind::Folder, "Northwind", r"D:\Clients"),
                r(RowKind::Folder, "Documents", r"C:\Users\sam"),
                r(RowKind::Folder, "Downloads", r"C:\Users\sam"),
            ],
            &[("Drives", 3), ("Favorites", 2), ("Recent folders", 1)],
        ),
        _ => {
            let mut rows = sectioned(
                vec![
                    r(RowKind::Folder, "Northwind", r"D:\Clients"),
                    r(RowKind::Folder, "Documents", r"C:\Users\sam"),
                    r(RowKind::Add, "Add “tracker” to favorites", r"D:\Projects\tracker"),
                    r(RowKind::Drive, "Local disk (C:)", "88 GB free of 476 GB"),
                    r(RowKind::Drive, "Data (D:)", "412 GB free of 1.8 TB"),
                    r(RowKind::Drive, "Media (E:)", "1.1 TB free of 3.6 TB"),
                    r(RowKind::Drive, "Network drive (Z:)", ""),
                    r(RowKind::Folder, "Downloads", r"C:\Users\sam"),
                    r(RowKind::Folder, "2026", r"D:\Archive\Finance\Published"),
                ],
                &[("Favorites", 3), ("Drives", 4), ("Recent folders", 2)],
            );
            rows[6].badge = "Offline".into();
            rows
        }
    }
}

/// A PC with every letter in use, and one label as long as the app lets it be.
pub fn many_drives(hit: Hit) -> Vec<ResultRow> {
    let drive = |l: char| {
        let label = if l == 'C' { "Northwind archive 2019 t…" } else { "Data" };
        row(RowKind::Drive, &format!("{label} ({l}:)"), "412 GB free of 1.8 TB", "", hit)
    };
    let mut rows: Vec<ResultRow> = ('A'..='Z').map(drive).collect();
    rows[2].badge = "Offline".into();
    sectioned(rows, &[("Drives", 26)])
}

/// For a folder below the heading "Favorites".
pub fn favorite_actions() -> Vec<ActionItem> {
    let a = |id: &str, label: &str, icon, shortcut: &str| ActionItem {
        id: id.into(),
        label: label.into(),
        icon,
        shortcut: shortcut.into(),
        ..Default::default()
    };
    vec![
        a("open", "Go to this folder", IconName::Open, "Enter"),
        a("reveal", "Show in folder", IconName::Folder, "Shift+Enter"),
        a("scope", "Search in this folder", IconName::Search, "Tab"),
        a("terminal", "Open terminal here", IconName::Terminal, ""),
        ActionItem { divider: true, ..a("copy-path", "Copy path", IconName::Copy, "") },
        a("copy-name", "Copy name", IconName::Copy, ""),
        a("copy", "Copy folder", IconName::Copy, ""),
        a("cut", "Cut folder", IconName::Cut, ""),
        ActionItem { divider: true, ..a("favorite", "Remove from favorites", IconName::Star, "Ctrl+D") },
        a("move-down", "Move down", IconName::ChevronDown, "Alt+↓"),
        a("properties", "Properties", IconName::Info, ""),
        a("menu", "Windows menu", IconName::Plus, ""),
        ActionItem { divider: true, ..a("rename", "Rename", IconName::Grip, "") },
        ActionItem { danger: true, ..a("recycle", "Move to Recycle Bin", IconName::Trash, "") },
    ]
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
        a("reveal", "Show in folder", IconName::Folder, "Shift+Enter"),
        a("open-with", "Open with", IconName::App, ""),
        ActionItem { divider: true, ..a("copy", "Copy file", IconName::Copy, "") },
        a("copy-path", "Copy path", IconName::Copy, ""),
        a("terminal", "Terminal here", IconName::Terminal, ""),
        a("favorite", "Add to favorites", IconName::Star, "Ctrl+D"),
        ActionItem { divider: true, danger: true, ..a("delete", "Move to recycle bin", IconName::Trash, "") },
    ]
}

pub fn preview() -> Preview {
    // A picture of a page: paper with text lines and a chart. The facts are those of src/preview.rs.
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(240, 300);
    for (i, px) in buf.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % 240) as i32, (i / 240) as i32);
        let line = (24..200).contains(&x) && y > 70 && y < 150 && y % 12 < 4 && x < 200 - (y / 12 * 37 % 60);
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
        name: "Quarterly report Q3.png".into(),
        kind: "PNG file".into(),
        image: Image::from_rgba8(buf),
        text: Default::default(),
        facts: model(vec![
            f("Preview", "240 × 300"),
            f("Size", "1.8 MB"),
            f("Modified", "Today 08:47"),
            f("Created", "14 Oct 2026"),
        ]),
    }
}

pub fn ready() -> Status {
    Status { kind: StatusKind::Ready, text: "1,284,310 items".into(), progress: -1.0 }
}
pub fn busy() -> Status {
    Status { kind: StatusKind::Busy, text: "Indexing D: 412,880 items".into(), progress: 0.42 }
}

fn deep_row(n: usize, query: &str, hit: Hit, selected: bool, icons: &[Image]) -> DeepRow {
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
        icon: icons[n % FILES.len()].clone(),
        size: f.3.into(),
        modified: f.4.into(),
        r#type: kind.into(),
        selected,
        ..Default::default()
    }
}

/// Builds rows on demand, as the real table model will.
pub struct LazyRows {
    pub count: usize,
    pub query: String,
    pub hit: Hit,
    icons: Vec<Image>,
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
            icons: FILES.iter().map(|f| icon(f.0, f.1, 16.0)).collect(),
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
            .then(|| deep_row(row, &self.query, self.hit, self.selected.borrow().contains(&row), &self.icons))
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
        detail: "Quarterly report Q3.png, report-template.xlsx and 1 more".into(),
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
    let menu = [
        ("Copy file", true),
        ("Show in folder", true),
        ("Copy path", true),
        ("Rename", false),
        ("Properties", false),
    ];
    w.set_menu(model(menu.map(|(label, on)| MenuRow { label: label.into(), on }).to_vec()));
    w.set_settings(SettingsData {
        start_with_windows: true,
        double_ctrl: true,
        double_ctrl_again_deep: true,
        folder_menu: true,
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
        update_automatically: true,
        index_personal_downloads: true,
        index_personal_desktop: true,
        index_personal_documents: true,
        index_personal_pictures: true,
        index_personal_music: true,
        index_personal_videos: true,
        index_visited: true,
        index_smart: true,
        ..Default::default()
    });
    let v = |name: &str, detail: &str, state, progress| VolumeRow {
        name: name.into(),
        detail: detail.into(),
        state,
        progress,
    };
    w.set_volumes(model(vec![
        v("Windows (C:)", "Only personal folders", VolumeState::Off, -1.0),
        v("Work (D:)", "NTFS, scanning, 412,880 items so far", VolumeState::Scanning, 0.42),
        v("Media (E:)", "NTFS, 96,204 items, paused", VolumeState::Paused, -1.0),
        v(r"\\nas\shared", "Offline, showing 40,118 known items", VolumeState::Offline, -1.0),
        v("USB (F:)", "exFAT, not indexed", VolumeState::Off, -1.0),
    ]));
    w.set_visited_folders(model(vec![r"C:\Tools\firmware".into()]));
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
    let f = |keyword: &str, exts: &str, limits: &str| KeywordRow {
        keyword: keyword.into(),
        name: exts.into(),
        target: limits.into(),
        web: false,
        enabled: true,
    };
    w.set_filters(model(vec![
        f("src", "rs;toml;slint;c;h;cpp;py;js;ts", ""),
        f("work", "docx;xlsx;pptx;pdf", r"In D:\Work"),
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
