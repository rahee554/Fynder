//! Finds Visual Studio Code. Only the places where its installers put it: never PATH or the current
//! folder, where another program of that name could lie.
use std::path::{Path, PathBuf};

/// Below the folder of installed programs. The regular version goes before the preview.
const PLACES: [&str; 2] = [r"Microsoft VS Code\Code.exe", r"Microsoft VS Code Insiders\Code - Insiders.exe"];

pub fn vs_code() -> Option<PathBuf> {
    let root = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let roots = [
        root("LOCALAPPDATA").map(|p| p.join("Programs")),
        root("ProgramW6432").or_else(|| root("ProgramFiles")),
        root("ProgramFiles(x86)"),
    ];
    find(&roots.into_iter().flatten().collect::<Vec<_>>(), Path::is_file)
}

fn find(roots: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    PLACES.iter().flat_map(|place| roots.iter().map(move |r| r.join(place))).find(|p| exists(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_regular_version_first_and_nothing_when_there_is_none() {
        let roots = [PathBuf::from(r"C:\U\Programs"), PathBuf::from(r"C:\Program Files")];
        let insiders = r"C:\U\Programs\Microsoft VS Code Insiders\Code - Insiders.exe";
        let code = r"C:\Program Files\Microsoft VS Code\Code.exe";
        let with = |there: &'static [&'static str]| find(&roots, |p| there.iter().any(|t| Path::new(t) == p));
        assert_eq!(with(&[]), None);
        assert_eq!(
            with(&["C:\\U\\Programs\\Microsoft VS Code Insiders\\Code - Insiders.exe"]),
            Some(insiders.into())
        );
        let both = find(&roots, |p| p == Path::new(insiders) || p == Path::new(code));
        assert_eq!(both, Some(code.into()));
    }
}
