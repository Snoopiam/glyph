//! The lists of things you can restyle: file types, Windows icons and app shortcuts.
use crate::winsys::{self, Src, Target};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Clone)]
pub enum Spec {
    /// File extension; the registry key is looked up when applying.
    FileType(String),
    Fixed(Target),
}

#[derive(Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub cat: usize,
    pub src: Src,
    pub spec: Spec,
    pub admin: bool,
}

impl Item {
    pub fn target(&self) -> Target {
        match &self.spec {
            Spec::FileType(e) => winsys::filetype_target(e),
            Spec::Fixed(t) => t.clone(),
        }
    }
}

pub const FT_CATS: [&str; 8] = ["Documents", "Audio", "Images", "Video", "Archives", "Code", "Fonts", "Other"];
const FT_LISTS: [&str; 7] = [
    "pdf docx doc xlsx xls csv pptx ppt txt rtf odt ods odp md epub xps one msg eml vsdx pub",
    "mp3 wav flac aac ogg wma m4a opus mid midi aiff alac amr",
    "png jpg jpeg gif bmp svg psd webp ico tiff tif raw heic heif avif cr2 nef dng ai eps",
    // no .ts here: it is TypeScript far more often than an MPEG stream (that's .m2ts / .mts)
    "mp4 mkv avi mov wmv webm flv m4v mpg mpeg 3gp m2ts mts vob",
    "zip rar 7z tar gz bz2 xz iso cab tgz zst img vhd vhdx",
    "rs py js ts jsx tsx html htm css scss json xml yaml yml toml c cpp h hpp cs java go rb php sh bat cmd ps1 sql lua kt swift ini cfg log ipynb vue dart",
    "ttf otf woff woff2 fon ttc",
];

pub fn file_types() -> Vec<Item> {
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    let mut push = |ext: String, cat: usize, out: &mut Vec<Item>| {
        let ext = ext.to_lowercase();
        if seen.insert(ext.clone()) {
            out.push(Item { id: format!("ft:{ext}"), name: ext.clone(), cat, src: Src::Ext(ext.clone()), spec: Spec::FileType(ext), admin: false });
        }
    };
    for (cat, list) in FT_LISTS.iter().enumerate() {
        for e in list.split_whitespace() {
            push(format!(".{e}"), cat, &mut out);
        }
    }
    let mut rest = winsys::known_extensions();
    rest.sort();
    for e in rest {
        push(e, 7, &mut out);
    }
    out
}

pub const WIN_CATS: [&str; 3] = ["Desktop & shell", "Folders", "Drives"];

pub fn windows_items() -> Vec<Item> {
    let mut v = vec![];
    let clsid = |id: &str, name: &str, guid: &str, value: &str, src: Src| Item { id: format!("sys:{id}"), name: name.into(), cat: 0, src, spec: Spec::Fixed(winsys::clsid_target(guid, value)), admin: false };
    let parse = |g: &str| Src::Parse(format!("::{g}"));
    for (id, name, g) in [
        ("thispc", "This PC", "{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
        ("network", "Network", "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}"),
        ("control", "Control Panel", "{26EE0668-A00A-44D7-9371-BEB064C98683}"),
        ("user", "User Folder", "{59031a47-3f72-44a7-89c5-5595fe6b30ee}"),
        ("onedrive", "OneDrive", "{018D5C66-4533-4307-9B53-224DE2ED1FE6}"),
        ("home", "Home", "{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"),
        ("gallery", "Gallery", "{e88865ea-0e1c-4e20-9aa6-edcd0212c87c}"),
        ("libraries", "Libraries", "{031E4825-7B94-4dc3-B131-E946B44C8DD5}"),
    ] {
        v.push(clsid(id, name, g, "", parse(g)));
    }
    let bin = "{645FF040-5081-101B-9F08-00AA002F954E}";
    // what Windows shows now: a per-user override, then the class's own DefaultIcon, then stock
    let bin_src = |value: &str, stock: i32| {
        let class = |hklm: bool| Target::Reg { hklm, path: format!(r"Software\Classes\CLSID\{bin}\DefaultIcon"), value: value.into() };
        live_or_stock(&[winsys::clsid_target(bin, value), class(false), class(true)], stock)
    };
    v.insert(2, clsid("bin_empty", "Recycle Bin (Empty)", bin, "Empty", bin_src("Empty", 31)));
    v.insert(3, clsid("bin_full", "Recycle Bin (Full)", bin, "Full", bin_src("Full", 32)));

    let folders: [(&str, &str, Option<PathBuf>); 7] = [
        ("desktop", "Desktop Folder", dirs::desktop_dir()),
        ("downloads", "Downloads Folder", dirs::download_dir()),
        ("documents", "Documents Folder", dirs::document_dir()),
        ("music", "Music Folder", dirs::audio_dir()),
        ("pictures", "Pictures Folder", dirs::picture_dir()),
        ("videos", "Videos Folder", dirs::video_dir()),
        ("public", "Public Folder", std::env::var("PUBLIC").ok().map(PathBuf::from)),
    ];
    for (id, name, p) in folders {
        if let Some(p) = p.filter(|p| p.is_dir()) {
            let s = p.to_string_lossy().to_string();
            // shared with every account, like the Public desktop's shortcuts (see apps())
            let admin = id == "public";
            v.push(Item { id: format!("dir:{id}"), name: name.into(), cat: 1, src: Src::Path(s.clone()), spec: Spec::Fixed(Target::Folder(s)), admin });
        }
    }
    let shell = |id: &str, name: &str, idx: u32, cat: usize| {
        let t = winsys::shell_icon_target(idx);
        Item { id: format!("shell:{id}"), name: name.into(), cat, src: live_or_stock(std::slice::from_ref(&t), idx as i32), spec: Spec::Fixed(t), admin: true }
    };
    v.push(shell("folder", "Every Folder", 3, 1));
    v.push(shell("folderopen", "Open Folder", 4, 1));
    v.push(shell("fixed", "Hard Drive", 8, 2));
    v.push(shell("usb", "USB Drive", 7, 2));
    v.push(shell("cd", "CD / DVD Drive", 11, 2));
    v.push(shell("netdrive", "Network Drive", 9, 2));
    v.push(shell("netoff", "Network Drive (Offline)", 10, 2));
    v.push(shell("floppy", "Floppy Drive", 6, 2));
    for l in b'A'..=b'Z' {
        let root = format!("{}:\\", l as char);
        if std::path::Path::new(&root).exists() {
            v.push(Item {
                id: format!("drive:{}", l as char),
                name: format!("Drive {}:", l as char),
                cat: 2,
                src: Src::Path(root),
                spec: Spec::Fixed(Target::Reg { hklm: true, path: format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\DriveIcons\{}\DefaultIcon", l as char), value: String::new() }),
                admin: true,
            });
        }
    }
    v
}

/// The icon the first of `targets` that is set points at, or a stock shell icon.
fn live_or_stock(targets: &[Target], stock: i32) -> Src {
    targets
        .iter()
        .find_map(|t| winsys::read(t).filter(|l| !l.trim().is_empty()))
        .map(|l| {
            let (p, i) = winsys::split_loc(&l);
            Src::File(p, i)
        })
        .unwrap_or(Src::Stock(stock))
}

/// Uninstaller shortcuts, not apps: "Uninstall X", "X Uninstall", or a shortcut to unins000.exe.
/// Apps that merely contain the word ("Revo Uninstaller") stay.
fn is_uninstaller(name: &str, target: Option<&str>) -> bool {
    let low = name.to_lowercase();
    let exe = target.and_then(|t| std::path::Path::new(t).file_stem().map(|s| s.to_string_lossy().to_lowercase())).unwrap_or_default();
    low == "uninstall" || low.starts_with("uninstall ") || low.ends_with(" uninstall") || exe.starts_with("unins0") || exe == "uninstall" || exe == "uninst"
}

pub const APP_CATS: [&str; 3] = ["Start menu", "Desktop", "Taskbar"];

pub fn app_dirs() -> Vec<(usize, PathBuf)> {
    let mut d = vec![];
    if let Some(a) = dirs::data_dir() {
        d.push((0, a.join(r"Microsoft\Windows\Start Menu\Programs")));
        d.push((2, a.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar")));
    }
    if let Ok(pd) = std::env::var("ProgramData") {
        d.push((0, PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs")));
    }
    if let Some(dk) = dirs::desktop_dir() {
        d.push((1, dk));
    }
    if let Ok(p) = std::env::var("PUBLIC") {
        d.push((1, PathBuf::from(p).join("Desktop")));
    }
    d
}

pub fn apps() -> Vec<Item> {
    let mut seen = BTreeSet::new();
    let mut v = vec![];
    for (cat, dir) in app_dirs() {
        for l in winsys::find_links(&dir) {
            let name = l.file_stem().unwrap_or_default().to_string_lossy().to_string();
            let s = l.to_string_lossy().to_string();
            let target = winsys::lnk_target(&s);
            // the same program linked twice in a list (per-user and all-users Start menu) shows once;
            // shortcuts to shell items have no target path and fall back to their name
            let key = target.as_deref().map(str::to_lowercase).unwrap_or_else(|| format!("name:{}", name.to_lowercase()));
            if is_uninstaller(&name, target.as_deref()) || !seen.insert((cat, key)) {
                continue;
            }
            let admin = s.to_lowercase().contains("programdata") || s.to_lowercase().contains("\\public\\");
            v.push(Item { id: format!("app:{s}"), name, cat, src: Src::Path(s.clone()), spec: Spec::Fixed(Target::Lnk(s)), admin });
        }
    }
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat_of(ext: &str) -> Option<&'static str> {
        FT_LISTS.iter().position(|l| l.split_whitespace().any(|e| e == ext)).map(|i| FT_CATS[i])
    }

    #[test]
    fn ts_is_code_not_video() {
        assert_eq!(cat_of("ts"), Some("Code"));
        assert_eq!(cat_of("m2ts"), Some("Video"));
        let all: Vec<&str> = FT_LISTS.iter().flat_map(|l| l.split_whitespace()).collect();
        let unique: BTreeSet<&str> = all.iter().copied().collect();
        assert_eq!(all.len(), unique.len(), "an extension listed in two categories lands in the first");
        assert!(all.iter().all(|e| *e == e.to_lowercase()));
    }

    #[test]
    fn uninstallers_are_dropped_but_not_apps_named_after_them() {
        assert!(is_uninstaller("Uninstall Node.js", None));
        assert!(is_uninstaller("Foo Uninstall", None));
        assert!(is_uninstaller("Foo", Some(r"C:\Program Files\Foo\unins000.exe")));
        assert!(!is_uninstaller("Revo Uninstaller", Some(r"C:\Program Files\Revo\RevoUnin.exe")));
        assert!(!is_uninstaller("Uninstaller Pro Docs", None));
    }
}
