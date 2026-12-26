//! Built-in type filters (`doc:`, `pic:` …). Extensions are folded and have no dot.
pub const DOC: &[&str] = &[
    "pdf", "doc", "docx", "docm", "dot", "dotx", "xls", "xlsx", "xlsm", "xlsb", "csv", "ppt", "pptx", "pptm",
    "pps", "ppsx", "txt", "rtf", "md", "odt", "ods", "odp", "epub", "mobi", "chm", "one", "vsd", "vsdx",
    "wps", "tex", "log", "pages", "numbers", "key",
];
pub const PIC: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "gif", "bmp", "webp", "svg", "ico", "tif", "tiff", "heic", "heif", "avif",
    "raw", "cr2", "cr3", "nef", "arw", "dng", "psd", "ai", "eps", "cdr",
];
/// Without `ts`: on the PCs of developers that is TypeScript.
pub const VIDEO: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "m2ts", "mts", "3gp", "vob",
    "ogv", "rmvb",
];
pub const AUDIO: &[&str] =
    &["mp3", "wav", "flac", "aac", "ogg", "opus", "m4a", "wma", "aiff", "ape", "mid", "midi", "amr", "alac"];
pub const APP: &[&str] = &["exe", "lnk", "appref-ms", "msi", "bat", "cmd", "url"];

/// Other words for the built-in filters. A custom filter of the same name goes first.
pub fn alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "image" | "images" | "img" | "photo" | "photos" | "picture" | "pictures" | "pics" => "pic",
        "videos" | "movie" | "movies" => "video",
        "music" | "song" | "songs" | "sound" => "audio",
        "document" | "documents" | "docs" => "doc",
        "folders" => "folder",
        "files" => "file",
        "apps" => "app",
        _ => return None,
    })
}

/// The extension list of a built-in filter name, if there is one.
pub fn builtin(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "doc" => DOC,
        "pic" => PIC,
        "video" => VIDEO,
        "audio" => AUDIO,
        _ => return None,
    })
}
