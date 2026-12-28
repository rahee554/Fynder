//! The result list as a file or as text for another program.
use index_engine::Ranked;
use search_core::Hit;
use std::borrow::Cow;
use std::path::Path;
use windows_platform::sys;

use crate::core::Core;

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    /// For Excel and the like: commas, and quotes where they are needed.
    Csv,
    /// One path per line.
    Paths,
    /// Tabs between the columns, as spreadsheets paste it.
    Table,
}

/// Rows that go to the clipboard at most.
pub const TABLE_MAX: usize = 100_000;

const HEAD: [&str; 5] = ["Name", "Folder", "Size", "Modified", "Path"];

fn cell(out: &mut String, text: &str, format: Format) {
    if format == Format::Csv && text.contains(['"', ',', '\r', '\n']) {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        // No file name has a tab or a new line on an ordinary drive, but another system may have made one.
        out.extend(text.chars().map(|c| if c.is_control() { ' ' } else { c }));
    }
}

fn line(out: &mut String, cells: [&str; 5], format: Format) {
    for (i, text) in cells.into_iter().enumerate() {
        if i > 0 {
            out.push(if format == Format::Csv { ',' } else { '\t' });
        }
        cell(out, text, format);
    }
    out.push_str("\r\n");
}

/// `2026-12-27 09:05`, which every spreadsheet reads as a date.
fn date(unix: i64) -> String {
    sys::local_time(unix).map_or(String::new(), |t| {
        format!("{:04}-{:02}-{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute)
    })
}

/// A name such as `=1+1.txt` would be calculated by a spreadsheet, so it gets an apostrophe. The path has the
/// name as it is.
fn plain(name: &str) -> Cow<'_, str> {
    if name.starts_with(['=', '+', '-', '@']) {
        format!("'{name}").into()
    } else {
        name.into()
    }
}

fn add(out: &mut String, hit: &Hit, format: Format) {
    let path = &*hit.path;
    if format == Format::Paths {
        cell(out, path, format);
        out.push_str("\r\n");
        return;
    }
    // In bytes, so that a spreadsheet can add them up.
    let size = hit.size.filter(|_| !hit.is_dir()).map(|s| s.to_string()).unwrap_or_default();
    let modified = hit.modified.map(date).unwrap_or_default();
    line(out, [&plain(hit.name()), hit.parent(), &size, &modified, path], format);
}

fn head(format: Format) -> String {
    let mut out = String::new();
    if format != Format::Table {
        // Excel takes a file without this mark for one in the old code page.
        out.push('\u{feff}');
    }
    if format != Format::Paths {
        line(&mut out, HEAD, format);
    }
    out
}

/// The rows as text, and how many there are: a file that is gone is left out.
pub fn text(core: &Core, rows: &[Ranked], format: Format) -> (String, usize) {
    let mut out = head(format);
    let mut count = 0;
    for hit in rows.iter().filter_map(|r| core.engine.resolve(r.record)) {
        add(&mut out, &hit, format);
        count += 1;
    }
    (out, count)
}

/// Writes the rows to `path` without holding all of the text in memory.
pub fn write(core: &Core, rows: &[Ranked], format: Format, path: &Path) -> std::io::Result<usize> {
    use std::io::Write;
    // Beside the file and then in its place: one that was there stays whole if this fails.
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.part", std::process::id()));
    let part = Path::new(&name);
    let written = (|| {
        let mut file =
            std::io::BufWriter::new(std::fs::OpenOptions::new().write(true).create_new(true).open(part)?);
        file.write_all(head(format).as_bytes())?;
        let (mut count, mut row) = (0, String::new());
        for hit in rows.iter().filter_map(|r| core.engine.resolve(r.record)) {
            row.clear();
            add(&mut row, &hit, format);
            file.write_all(row.as_bytes())?;
            count += 1;
        }
        file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(part, path)?;
        Ok(count)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells() {
        let row = |format| {
            let mut out = String::new();
            line(&mut out, ["a, b.txt", "D:\\x", "5", "", "say \"hi\"\t"], format);
            out
        };
        assert_eq!(row(Format::Csv), "\"a, b.txt\",D:\\x,5,,\"say \"\"hi\"\"\t\"\r\n");
        assert_eq!(row(Format::Table), "a, b.txt\tD:\\x\t5\t\tsay \"hi\" \r\n");
        assert_eq!(head(Format::Csv), "\u{feff}Name,Folder,Size,Modified,Path\r\n");
        assert_eq!(head(Format::Paths), "\u{feff}");
        assert!(head(Format::Table).starts_with("Name\tFolder"));
    }

    #[test]
    fn names_are_never_formulas() {
        assert_eq!(["=1+1.txt", "-a", "a=b"].map(|n| plain(n).into_owned()), ["'=1+1.txt", "'-a", "a=b"]);
    }

    #[test]
    fn dates_are_sortable() {
        let d = date(1_800_000_000);
        assert_eq!((d.len(), &d[..8], &d[10..11]), (16, "2027-01-", " "));
    }
}
