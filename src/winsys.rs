//! Everything that touches Windows: reading icons, writing icon overrides, and undoing them.
//! All writes go to the current user (HKCU, the user's own folders and shortcuts) except the
//! few "needs admin" system icons, which are reported as errors when not elevated.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ, STGM_READWRITE};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ExtractIconExW, IShellLinkW, SHChangeNotify, SHDefExtractIconW, SHGetFileInfoW, SHGetImageList, SHGetStockIconInfo, SHParseDisplayName, ShellLink, SHCNE_ASSOCCHANGED, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNF_IDLIST,
    SHCNF_PATHW, SHFILEINFOW, SHGFI_FLAGS, SHGFI_PIDL, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHGSI_SYSICONINDEX, SHIL_EXTRALARGE, SHIL_JUMBO, SHSTOCKICONID, SHSTOCKICONINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, REG_SZ};
use winreg::{RegKey, RegValue};

pub struct Rgba {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// Where to read an item's current (on-screen) icon from.
#[derive(Clone, Debug)]
pub enum Src {
    Ext(String),
    Path(String),
    Parse(String),
    Stock(i32),
    /// An icon file / exe / dll with an index ("path,idx" style).
    File(String, i32),
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// Split "C:\x\y.dll,-12" into (path, index). A missing index means 0.
pub fn split_loc(loc: &str) -> (String, i32) {
    let (p, i) = split_loc_raw(loc);
    (expand(&p), i)
}

/// [`split_loc`] without expanding `%SystemRoot%`-style variables: shortcuts store those as
/// written, and Restore must put back exactly what was there.
pub fn split_loc_raw(loc: &str) -> (String, i32) {
    let loc = loc.trim().trim_matches('"');
    if let Some((p, i)) = loc.rsplit_once(',') {
        if let Ok(i) = i.trim().parse() {
            return (p.trim().trim_matches('"').to_string(), i);
        }
    }
    (loc.to_string(), 0)
}

/// `%SystemRoot%`-style variables expanded the way Windows does (Win32 ExpandEnvironmentStringsW:
/// unknown names stay as written, later ones still expand).
pub fn expand(s: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    if !s.contains('%') {
        return s.to_string();
    }
    let src = wide(s);
    let src = PCWSTR(src.as_ptr());
    // first call reports the size needed (in u16s, with the terminator)
    let need = unsafe { ExpandEnvironmentStringsW(src, None) } as usize;
    if need == 0 {
        return s.to_string();
    }
    let mut buf = vec![0u16; need];
    let got = unsafe { ExpandEnvironmentStringsW(src, Some(&mut buf)) } as usize;
    if got == 0 || got > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..got - 1])
}

/// A shortcut's icon location whose file is gone (after expanding environment variables, so a
/// valid `%SystemRoot%\...` icon is never taken for missing). Empty = the target's own icon.
pub fn icon_file_missing(loc: &str) -> bool {
    let (file, _) = split_loc(loc);
    !file.is_empty() && !Path::new(&file).exists()
}

pub fn load_icon(src: &Src) -> Option<Rgba> {
    load_icon_sized(src, false)
}

/// 256px version for the Icon Editor. Icons without a real 256px layer come back small in the
/// corner of the jumbo frame, so those fall back to the 48px image.
pub fn load_icon_large(src: &Src) -> Option<Rgba> {
    let big = load_icon_sized(src, true)?;
    let (mut mx, mut my) = (0, 0);
    for y in 0..big.h {
        for x in 0..big.w {
            if big.px[(y * big.w + x) * 4 + 3] > 8 {
                mx = mx.max(x);
                my = my.max(y);
            }
        }
    }
    if big.w >= 128 && mx < 64 && my < 64 {
        load_icon_sized(src, false)
    } else {
        Some(big)
    }
}

/// One extraction at a time: concurrent SHGetFileInfo / system image list lookups for the same
/// type from the icon loader and QuickLook threads can come back empty (a grey tile).
static SHELL_ICONS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load_icon_sized(src: &Src, jumbo: bool) -> Option<Rgba> {
    let _one = SHELL_ICONS.lock().unwrap_or_else(|e| e.into_inner());
    let size = if jumbo { 256 } else { 48 };
    unsafe {
        let idx = match src {
            Src::Ext(e) => sys_index(&wide(e), FILE_ATTRIBUTE_NORMAL, SHGFI_USEFILEATTRIBUTES),
            Src::Path(p) => sys_index(&wide(p), FILE_FLAGS_AND_ATTRIBUTES(0), SHGFI_FLAGS(0)),
            Src::Parse(name) => {
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                SHParseDisplayName(&HSTRING::from(name.as_str()), None, &mut pidl, 0, None).ok()?;
                let mut info = SHFILEINFOW::default();
                let r = SHGetFileInfoW(PCWSTR(pidl as *const u16), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_PIDL | SHGFI_SYSICONINDEX);
                CoTaskMemFree(Some(pidl as *const _));
                (r != 0).then_some(info.iIcon)
            }
            Src::Stock(id) => {
                let mut s = SHSTOCKICONINFO { cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32, ..Default::default() };
                SHGetStockIconInfo(SHSTOCKICONID(*id), SHGSI_SYSICONINDEX, &mut s).ok()?;
                Some(s.iSysImageIndex)
            }
            Src::File(p, i) => {
                let mut h = HICON::default();
                if SHDefExtractIconW(&HSTRING::from(p.as_str()), *i, 0, Some(&mut h), None, size).is_err() || h.is_invalid() {
                    return None;
                }
                return hicon_to_rgba(h);
            }
        }?;
        let list: IImageList = SHGetImageList(if jumbo { SHIL_JUMBO } else { SHIL_EXTRALARGE } as i32).ok()?;
        let h = list.GetIcon(idx, ILD_TRANSPARENT.0).ok()?;
        hicon_to_rgba(h)
    }
}

unsafe fn sys_index(path: &[u16], attr: FILE_FLAGS_AND_ATTRIBUTES, extra: SHGFI_FLAGS) -> Option<i32> {
    let mut info = SHFILEINFOW::default();
    let r = SHGetFileInfoW(PCWSTR(path.as_ptr()), attr, Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX | extra);
    (r != 0).then_some(info.iIcon)
}

unsafe fn hicon_to_rgba(h: HICON) -> Option<Rgba> {
    let mut ii = ICONINFO::default();
    let ok = GetIconInfo(h, &mut ii).is_ok();
    let _ = DestroyIcon(h);
    if !ok {
        return None;
    }
    let cleanup = |ii: &ICONINFO| {
        let _ = DeleteObject(HGDIOBJ(ii.hbmColor.0));
        let _ = DeleteObject(HGDIOBJ(ii.hbmMask.0));
    };
    if ii.hbmColor.is_invalid() {
        cleanup(&ii);
        return None;
    }
    let mut bm = BITMAP::default();
    GetObjectW(HGDIOBJ(ii.hbmColor.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
    let (w, hgt) = (bm.bmWidth.max(1) as usize, bm.bmHeight.max(1) as usize);
    let dc = CreateCompatibleDC(None);
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w as i32, biHeight: -(hgt as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
        ..Default::default()
    };
    let mut px = vec![0u8; w * hgt * 4];
    GetDIBits(dc, ii.hbmColor, 0, hgt as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
    if px.chunks(4).all(|c| c[3] == 0) {
        // Old-style icon without alpha: build alpha from the AND mask.
        let mut mask = vec![0u8; w * hgt * 4];
        GetDIBits(dc, ii.hbmMask, 0, hgt as u32, Some(mask.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        for (c, m) in px.chunks_mut(4).zip(mask.chunks(4)) {
            c[3] = if m[0] == 0 { 255 } else { 0 };
        }
    }
    let _ = DeleteDC(dc);
    cleanup(&ii);
    for c in px.chunks_mut(4) {
        c.swap(0, 2);
    }
    Some(Rgba { w, h: hgt, px })
}

/// How many icons an .exe/.dll/.ico holds.
pub fn icon_count(path: &str) -> u32 {
    unsafe { ExtractIconExW(&HSTRING::from(path), -1, None, None, 0) }
}

// ---------------------------------------------------------------- writing icons

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Target {
    Reg { hklm: bool, path: String, value: String },
    Lnk(String),
    Folder(String),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Backup {
    pub prev: Option<String>,
    pub expand: bool,
    pub created: bool,
    /// Folders: whether the folder was already read-only (Glyph sets it so Explorer reads
    /// desktop.ini). None in backups from before v0.1.4: left as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was_readonly: Option<bool>,
}

fn root(hklm: bool) -> RegKey {
    RegKey::predef(if hklm { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER })
}

fn err(e: impl std::fmt::Display) -> String {
    let s = e.to_string();
    if s.contains("denied") || s.contains("(os error 5)") {
        "Windows needs administrator rights for this one. Restart Glyph as administrator to continue.".into()
    } else {
        s
    }
}

fn reg_str(v: &RegValue) -> Option<(String, bool)> {
    if v.vtype != REG_SZ && v.vtype != REG_EXPAND_SZ {
        return None;
    }
    let u: Vec<u16> = v.bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let s = String::from_utf16_lossy(&u).trim_end_matches('\0').to_string();
    Some((s, v.vtype == REG_EXPAND_SZ))
}

fn reg_write(k: &RegKey, name: &str, s: &str, expand: bool) -> std::io::Result<()> {
    let bytes = wide(s).iter().flat_map(|u| u.to_le_bytes()).collect();
    k.set_raw_value(name, &RegValue { bytes, vtype: if expand { REG_EXPAND_SZ } else { REG_SZ } })
}

pub fn apply(t: &Target, icon: &str) -> Result<Backup, String> {
    let b = match t {
        Target::Reg { hklm, path, value } => {
            let r = root(*hklm);
            let created = r.open_subkey(path).is_err();
            let (k, _) = r.create_subkey(path).map_err(err)?;
            let prev = k.get_raw_value(value).ok().and_then(|v| reg_str(&v));
            // a %SystemRoot%-style path must stay REG_EXPAND_SZ or Windows reads it literally
            reg_write(&k, value, icon, icon.contains('%')).map_err(err)?;
            Backup { expand: prev.as_ref().is_some_and(|p| p.1), prev: prev.map(|p| p.0), created, was_readonly: None }
        }
        Target::Lnk(p) => {
            let prev = lnk_icon(p);
            let (ip, ii) = split_loc_raw(icon);
            lnk_set_icon(p, &ip, ii).map_err(err)?;
            Backup { prev, ..Default::default() }
        }
        Target::Folder(dir) => {
            let (text, existed) = ini_read(dir);
            let prev = ini_get(&text, "IconResource");
            let was_readonly = folder_attrs(dir).map(|a| a & FILE_ATTRIBUTE_READONLY.0 != 0);
            ini_write(dir, &ini_set(&text, "IconResource", Some(icon))).map_err(err)?;
            Backup { prev, created: !existed, expand: false, was_readonly }
        }
    };
    notify(t);
    Ok(b)
}

pub fn restore(t: &Target, b: &Backup) -> Result<(), String> {
    match t {
        Target::Reg { hklm, path, value } => {
            let r = root(*hklm);
            if let Ok(k) = r.open_subkey_with_flags(path, winreg::enums::KEY_ALL_ACCESS) {
                match &b.prev {
                    Some(p) => reg_write(&k, value, p, b.expand).map_err(err)?,
                    None => {
                        let _ = k.delete_value(value);
                    }
                }
            }
            if b.created {
                let _ = r.delete_subkey(path); // only succeeds when we left it empty
            }
        }
        Target::Lnk(p) => {
            let (ip, ii) = b.prev.as_deref().map(split_loc_raw).unwrap_or_default();
            lnk_set_icon(p, &ip, ii).map_err(err)?;
        }
        Target::Folder(dir) => {
            let ini = Path::new(dir).join("desktop.ini");
            let (text, _) = ini_read(dir);
            let text = ini_set(&text, "IconResource", b.prev.as_deref());
            if b.created && text.lines().filter(|l| !l.trim().is_empty()).count() <= 1 {
                set_attrs(&ini, FILE_ATTRIBUTE_NORMAL.0);
                std::fs::remove_file(&ini).map_err(err)?;
                // the read-only mark Glyph added only told Explorer to read that desktop.ini
                if b.was_readonly == Some(false) {
                    if let Some(a) = folder_attrs(dir) {
                        set_attrs(Path::new(dir), a & !FILE_ATTRIBUTE_READONLY.0);
                    }
                }
            } else {
                ini_write(dir, &text).map_err(err)?;
            }
        }
    }
    notify(t);
    Ok(())
}

/// The icon location currently set for a target, if any.
pub fn read(t: &Target) -> Option<String> {
    match t {
        Target::Reg { hklm, path, value } => root(*hklm).open_subkey(path).ok()?.get_raw_value(value).ok().and_then(|v| reg_str(&v)).map(|v| v.0),
        Target::Lnk(p) => lnk_icon(p),
        Target::Folder(d) => ini_get(&ini_read(d).0, "IconResource"),
    }
}

fn notify(t: &Target) {
    unsafe {
        match t {
            Target::Reg { .. } => SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None),
            Target::Lnk(p) | Target::Folder(p) => {
                // the item itself, then the folder showing it: Explorer redraws a replaced shortcut
                // (or folder) icon in its parent window only when told the parent changed
                let w = wide(p);
                SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(w.as_ptr() as *const _), None);
                let parent = Path::new(p).parent().map(|d| d.to_string_lossy().to_string()).filter(|d| !d.is_empty()).unwrap_or_else(|| p.clone());
                let wp = wide(&parent);
                SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(wp.as_ptr() as *const _), None);
            }
        }
    }
}

/// Registry key whose DefaultIcon decides a file extension's icon for this user.
pub fn filetype_target(ext: &str) -> Target {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let hkcr = RegKey::predef(HKEY_CLASSES_ROOT);
    let choice = hkcu.open_subkey(format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{ext}\UserChoice")).and_then(|k| k.get_value::<String, _>("ProgId")).ok();
    let progid = choice.or_else(|| hkcr.open_subkey(ext).and_then(|k| k.get_value::<String, _>("")).ok()).filter(|s| !s.is_empty() && hkcr.open_subkey(s).is_ok());
    let key = progid.unwrap_or_else(|| ext.to_string());
    Target::Reg { hklm: false, path: format!(r"Software\Classes\{key}\DefaultIcon"), value: String::new() }
}

pub fn clsid_target(clsid: &str, value: &str) -> Target {
    Target::Reg { hklm: false, path: format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID\{clsid}\DefaultIcon"), value: value.into() }
}

pub fn shell_icon_target(index: u32) -> Target {
    Target::Reg { hklm: true, path: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons".into(), value: index.to_string() }
}

/// Every extension Windows knows about (HKEY_CLASSES_ROOT\.xxx).
pub fn known_extensions() -> Vec<String> {
    RegKey::predef(HKEY_CLASSES_ROOT).enum_keys().filter_map(Result::ok).filter(|k| k.starts_with('.') && k.len() > 1 && !k.contains(' ')).map(|k| k.to_lowercase()).collect()
}

// ---------------------------------------------------------------- shortcuts

unsafe fn lnk_open(path: &str, mode: windows::Win32::System::Com::STGM) -> windows::core::Result<(IShellLinkW, IPersistFile)> {
    com_init();
    let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    let pf: IPersistFile = sl.cast()?;
    pf.Load(&HSTRING::from(path), mode)?;
    Ok((sl, pf))
}

pub fn lnk_icon(path: &str) -> Option<String> {
    unsafe {
        let (sl, _) = lnk_open(path, STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        let mut idx = 0;
        sl.GetIconLocation(&mut buf, &mut idx).ok()?;
        let s = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
        (!s.is_empty()).then(|| format!("{s},{idx}"))
    }
}

/// The file a shortcut opens (empty for shortcuts to shell items like Control Panel).
pub fn lnk_target(path: &str) -> Option<String> {
    unsafe {
        let (sl, _) = lnk_open(path, STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        sl.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let s = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
        (!s.is_empty()).then_some(s)
    }
}

fn lnk_set_icon(path: &str, icon: &str, idx: i32) -> windows::core::Result<()> {
    unsafe {
        let (sl, pf) = lnk_open(path, STGM_READWRITE)?;
        sl.SetIconLocation(&HSTRING::from(icon), idx)?;
        pf.Save(PCWSTR::null(), true)
    }
}

/// Shortcuts whose custom icon file no longer exists. Clearing the icon makes Windows
/// fall back to the program's own icon.
pub fn repair_shortcuts(dirs: &[PathBuf]) -> (usize, usize) {
    let (mut fixed, mut failed) = (0, 0);
    for d in dirs {
        for l in find_links(d) {
            let p = l.to_string_lossy().to_string();
            if let Some(loc) = lnk_icon(&p) {
                if icon_file_missing(&loc) {
                    if lnk_set_icon(&p, "", 0).is_ok() {
                        fixed += 1;
                    } else {
                        failed += 1;
                    }
                }
            }
        }
    }
    (fixed, failed)
}

pub fn find_links(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                out.push(p);
            }
        }
    }
    out
}

// ---------------------------------------------------------------- desktop.ini

fn ini_read(dir: &str) -> (String, bool) {
    let Ok(b) = std::fs::read(Path::new(dir).join("desktop.ini")) else { return (String::new(), false) };
    let text = if b.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = b[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u)
    } else {
        String::from_utf8_lossy(&b).into_owned()
    };
    (text, true)
}

fn ini_get(text: &str, key: &str) -> Option<String> {
    let mut in_sec = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            in_sec = t.eq_ignore_ascii_case("[.ShellClassInfo]");
        } else if in_sec {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

/// Set (or with None, remove) a key in [.ShellClassInfo], keeping everything else.
pub fn ini_set(text: &str, key: &str, val: Option<&str>) -> String {
    let mut out: Vec<String> = vec![];
    let (mut in_sec, mut found_sec, mut done) = (false, false, false);
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if in_sec && !done {
                if let Some(v) = val {
                    out.push(format!("{key}={v}"));
                }
                done = true;
            }
            in_sec = t.eq_ignore_ascii_case("[.ShellClassInfo]");
            found_sec |= in_sec;
        } else if in_sec {
            if let Some((k, _)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    if let Some(v) = val {
                        out.push(format!("{key}={v}"));
                    }
                    done = true;
                    continue;
                }
            }
        }
        out.push(l.to_string());
    }
    if !done {
        if let Some(v) = val {
            if !found_sec {
                out.insert(0, "[.ShellClassInfo]".into());
                out.insert(1, format!("{key}={v}"));
            } else {
                out.push(format!("{key}={v}"));
            }
        }
    }
    out.join("\r\n") + "\r\n"
}

fn folder_attrs(dir: &str) -> Option<u32> {
    let a = unsafe { GetFileAttributesW(&HSTRING::from(dir)) };
    (a != INVALID_FILE_ATTRIBUTES).then_some(a)
}

fn set_attrs(p: &Path, a: u32) {
    unsafe {
        let _ = SetFileAttributesW(&HSTRING::from(p.as_os_str()), FILE_FLAGS_AND_ATTRIBUTES(a));
    }
}

fn ini_write(dir: &str, text: &str) -> std::io::Result<()> {
    let ini = Path::new(dir).join("desktop.ini");
    set_attrs(&ini, FILE_ATTRIBUTE_NORMAL.0); // hidden files can't be overwritten
    let mut b = vec![0xFF, 0xFE];
    b.extend(text.encode_utf16().flat_map(|u| u.to_le_bytes()));
    std::fs::write(&ini, b)?;
    set_attrs(&ini, FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0);
    unsafe {
        let a = GetFileAttributesW(&HSTRING::from(dir));
        if a != INVALID_FILE_ATTRIBUTES {
            set_attrs(Path::new(dir), a | FILE_ATTRIBUTE_READONLY.0); // tells Explorer to read desktop.ini
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- misc system actions

pub fn refresh_icon_cache() {
    let _ = std::process::Command::new("ie4uinit.exe").arg("-show").status();
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Restarts Explorer after deleting the icon cache database files.
pub fn deep_clean_icon_cache() {
    use std::process::Command;
    let _ = Command::new("taskkill").args(["/f", "/im", "explorer.exe"]).status();
    if let Some(l) = dirs::data_local_dir() {
        if let Ok(rd) = std::fs::read_dir(l.join(r"Microsoft\Windows\Explorer")) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if n.starts_with("iconcache") && n.ends_with(".db") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
    let _ = std::fs::remove_file(dirs::data_local_dir().unwrap_or_default().join("IconCache.db"));
    let _ = Command::new("explorer.exe").spawn();
}

const ADV: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn icons_only() -> bool {
    root(false).open_subkey(ADV).and_then(|k| k.get_value::<u32, _>("IconsOnly")).unwrap_or(0) == 1
}
pub fn set_icons_only(on: bool) {
    if let Ok((k, _)) = root(false).create_subkey(ADV) {
        let _ = k.set_value("IconsOnly", &(on as u32));
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}
pub fn launch_on_startup() -> bool {
    root(false).open_subkey(RUN).and_then(|k| k.get_value::<String, _>("Glyph")).is_ok()
}
pub fn set_launch_on_startup(on: bool, tray: bool) {
    if let Ok((k, _)) = root(false).create_subkey(RUN) {
        let _ = k.delete_value("Iconsmith"); // entry from before the rename
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let arg = if tray { " --minimized" } else { "" };
            let _ = k.set_value("Glyph", &format!("\"{}\"{arg}", exe.display()));
        } else {
            let _ = k.delete_value("Glyph");
        }
    }
}

const URI_KEY: &str = r"Software\Classes\glyph";

pub fn uri_registered() -> bool {
    root(false).open_subkey(format!(r"{URI_KEY}\shell\open\command")).is_ok()
}

/// Register (or remove) the per-user `glyph://` link handler.
pub fn register_uri(on: bool) {
    let r = root(false);
    if !on {
        let _ = r.delete_subkey_all(URI_KEY);
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    if let Ok((k, _)) = r.create_subkey(URI_KEY) {
        let _ = k.set_value("", &"URL:Glyph Action");
        let _ = k.set_value("URL Protocol", &"");
    }
    if let Ok((k, _)) = r.create_subkey(format!(r"{URI_KEY}\shell\open\command")) {
        let _ = k.set_value("", &format!("\"{}\" --uri \"%1\"", exe.display()));
    }
}

/// API keys live in Windows Credential Manager (generic credentials, this user only), never in
/// Glyph's own files.
pub fn cred_get(target: &str) -> Option<String> {
    use windows::Win32::Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC};
    unsafe {
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        CredReadW(&HSTRING::from(target), CRED_TYPE_GENERIC, 0, &mut p).ok()?;
        let c = &*p;
        let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec();
        CredFree(p as *const _);
        String::from_utf8(blob).ok()
    }
}

pub fn cred_set(target: &str, secret: &str) -> Result<(), String> {
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::{CredWriteW, CREDENTIALW, CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};
    let mut name = wide(target);
    let mut user = wide("Glyph");
    let mut blob = secret.as_bytes().to_vec();
    let c = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    unsafe { CredWriteW(&c, 0) }.map_err(|e| e.message())
}

pub fn cred_clear(target: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    match unsafe { CredDeleteW(&HSTRING::from(target), CRED_TYPE_GENERIC, 0) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == windows::Win32::Foundation::ERROR_NOT_FOUND.to_hresult() => Ok(()),
        Err(e) => Err(e.message()),
    }
}

/// Explorer right-click entries, per user (HKCU, no admin): folders and every file type.
const CTX_KEYS: [&str; 2] = [r"Directory\shell\Glyph", r"*\shell\Glyph"];

pub fn context_menu_registered() -> bool {
    context_menu_at(r"Software\Classes")
}

/// Show or remove "Edit with Glyph" in Explorer's context menu for folders and files.
pub fn register_context_menu(on: bool) -> Result<(), String> {
    set_context_menu_at(r"Software\Classes", on, &std::env::current_exe().map_err(|e| e.to_string())?)
}

fn context_menu_at(base: &str) -> bool {
    CTX_KEYS.iter().all(|k| root(false).open_subkey(format!(r"{base}\{k}\command")).is_ok())
}

fn set_context_menu_at(base: &str, on: bool, exe: &Path) -> Result<(), String> {
    let r = root(false);
    for k in CTX_KEYS {
        let key = format!(r"{base}\{k}");
        if !on {
            match r.delete_subkey_all(&key) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(err(e)),
                _ => {}
            }
            continue;
        }
        let (menu, _) = r.create_subkey(&key).map_err(err)?;
        menu.set_value("", &"Edit with Glyph").map_err(err)?;
        menu.set_value("Icon", &format!("\"{}\",0", exe.display())).map_err(err)?;
        let (cmd, _) = r.create_subkey(format!(r"{key}\command")).map_err(err)?;
        cmd.set_value("", &format!("\"{}\" --edit \"%1\"", exe.display())).map_err(err)?;
    }
    Ok(())
}

/// Relaunch Glyph elevated (UAC prompt). True if the new process started; false if the user
/// declined the prompt, so the caller keeps this window open.
pub fn restart_as_admin() -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().unwrap_or_default();
    // --after-restart: the new copy waits for this one to close instead of deferring to it
    let r = unsafe { ShellExecuteW(HWND::default(), &HSTRING::from("runas"), &HSTRING::from(exe.as_os_str()), &HSTRING::from(AFTER_RESTART), PCWSTR::null(), SW_SHOWNORMAL) };
    r.0 as isize > 32
}

/// Passed to the copy that [`restart_as_admin`] starts.
pub const AFTER_RESTART: &str = "--after-restart";

/// Per-session name of the "one Glyph at a time" lock.
const INSTANCE_MUTEX: &str = r"Local\Glyph.SingleInstance";

/// Take the one-copy lock, waiting up to `wait` for another Glyph to close (an admin restart
/// starts us before the old window has gone). False when another copy still holds it: two
/// copies would each keep their own list of changes, and the last to save would drop the
/// other's backups. The handle stays open until this process exits, which releases the lock.
pub fn single_instance(wait: std::time::Duration) -> bool {
    named_lock(INSTANCE_MUTEX, wait)
}

fn named_lock(name: &str, wait: std::time::Duration) -> bool {
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    let start = std::time::Instant::now();
    loop {
        // an elevated copy's lock can't be opened from a normal one (access denied): also "taken"
        if let Ok(h) = unsafe { CreateMutexW(None, false, &HSTRING::from(name)) } {
            if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
                return true;
            }
            let _ = unsafe { CloseHandle(h) };
        }
        if start.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Bring the Glyph window that's already open to the front (restored if minimized).
pub fn show_running_glyph() {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
    unsafe {
        if let Ok(h) = FindWindowW(PCWSTR::null(), &HSTRING::from(crate::brand::TITLE)) {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Is this a "needs administrator rights" error (shown with an inline Restart button)?
pub fn needs_admin(msg: &str) -> bool {
    msg.contains("administrator rights")
}

/// Files dropped from Explorer, and where (client pixels) the last drop landed.
type Drops = (Vec<PathBuf>, Option<(i32, i32)>);
static DROPS: std::sync::Mutex<Drops> = std::sync::Mutex::new((Vec::new(), None));
static WAKE: std::sync::OnceLock<eframe::egui::Context> = std::sync::OnceLock::new();
/// Glyph's main window, once the drop hook found it.
static MAIN_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// The mouse cursor in Glyph's window client pixels. OLE drops (the path winit uses) carry no
/// position and egui stops tracking the pointer during an OS drag, so a drop is placed by asking
/// Windows where the cursor is when the drop is handled.
pub fn cursor_in_window() -> Option<(i32, i32)> {
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let h = MAIN_HWND.load(std::sync::atomic::Ordering::Relaxed);
    if h == 0 {
        return None;
    }
    let mut pt = windows::Win32::Foundation::POINT::default();
    unsafe {
        GetCursorPos(&mut pt).ok()?;
        ScreenToClient(HWND(h as *mut _), &mut pt).as_bool().then_some((pt.x, pt.y))
    }
}

/// Files dropped from Explorer since the last call, with the drop point in window client pixels
/// (egui's own pointer position is stale after an OS drag).
pub fn take_drops() -> Drops {
    std::mem::take(&mut *DROPS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Accept Explorer file drops on this thread's main window through the shell's WM_DROPFILES path.
/// winit's OLE drop target never delivered Explorer drops here, and OLE drops are blocked
/// entirely when Glyph runs elevated; WM_DROPFILES with a message filter works in both cases.
/// Returns true once hooked (call each frame until it does).
pub fn hook_drops(ctx: &eframe::egui::Context) -> bool {
    use windows::Win32::Foundation::{BOOL, LPARAM};
    use windows::Win32::System::Ole::RevokeDragDrop;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Shell::{DragAcceptFiles, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{ChangeWindowMessageFilterEx, EnumThreadWindows, GetWindow, IsWindowVisible, GW_OWNER, MSGFLT_ALLOW, WM_COPYDATA, WM_DROPFILES};
    unsafe extern "system" fn find(h: HWND, out: LPARAM) -> BOOL {
        if IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() {
            *(out.0 as *mut HWND) = h;
            return BOOL(0);
        }
        BOOL(1)
    }
    unsafe {
        let mut hwnd = HWND::default();
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(find), LPARAM(&mut hwnd as *mut HWND as isize));
        if hwnd.is_invalid() {
            return false;
        }
        let _ = RevokeDragDrop(hwnd);
        DragAcceptFiles(hwnd, true);
        for m in [WM_DROPFILES, WM_COPYDATA, 0x0049 /* WM_COPYGLOBALDATA */] {
            let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
        }
        let _ = WAKE.set(ctx.clone());
        MAIN_HWND.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        SetWindowSubclass(hwnd, Some(drop_proc), 0x6C79, 0).as_bool()
    }
}

unsafe extern "system" fn drop_proc(h: HWND, msg: u32, wp: windows::Win32::Foundation::WPARAM, lp: windows::Win32::Foundation::LPARAM, _: usize, _: usize) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::Shell::{DefSubclassProc, DragFinish, DragQueryFileW, DragQueryPoint, HDROP};
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_DROPFILES {
        let hd = HDROP(wp.0 as *mut _);
        let n = DragQueryFileW(hd, u32::MAX, None);
        let mut got = Vec::new();
        for i in 0..n {
            let mut buf = vec![0u16; DragQueryFileW(hd, i, None) as usize + 1];
            let len = DragQueryFileW(hd, i, Some(&mut buf)) as usize;
            got.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
        }
        let mut pt = windows::Win32::Foundation::POINT::default();
        let at = DragQueryPoint(hd, &mut pt).as_bool().then_some((pt.x, pt.y));
        DragFinish(hd);
        let mut d = DROPS.lock().unwrap_or_else(|e| e.into_inner());
        d.0.extend(got);
        d.1 = at.or(d.1);
        if let Some(c) = WAKE.get() {
            c.request_repaint();
        }
        return windows::Win32::Foundation::LRESULT(0);
    }
    DefSubclassProc(h, msg, wp, lp)
}

pub fn is_admin() -> bool {
    // Writing a harmless HKLM-only check: opening the key for write fails without elevation.
    root(true).open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows\CurrentVersion", winreg::enums::KEY_WRITE).is_ok()
}

pub fn open_url(url: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
}

#[allow(dead_code)]
fn _unused(_: HWND) {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ini_roundtrip() {
        let t = "[.ShellClassInfo]\r\nLocalizedResourceName=@x,-1\r\nIconResource=a.dll,3\r\n[ViewState]\r\nMode=\r\n";
        assert_eq!(ini_get(t, "IconResource").as_deref(), Some("a.dll,3"));
        let s = ini_set(t, "IconResource", Some("b.ico,0"));
        assert_eq!(ini_get(&s, "IconResource").as_deref(), Some("b.ico,0"));
        assert!(s.contains("LocalizedResourceName") && s.contains("[ViewState]"));
        let r = ini_set(&s, "IconResource", None);
        assert_eq!(ini_get(&r, "IconResource"), None);
        let n = ini_set("", "IconResource", Some("c.ico,0"));
        assert_eq!(ini_get(&n, "IconResource").as_deref(), Some("c.ico,0"));
        assert_eq!(split_loc("C:\\a b\\x.dll,-12"), ("C:\\a b\\x.dll".into(), -12));
        assert_eq!(split_loc("C:\\x.ico"), ("C:\\x.ico".into(), 0));
        // shortcuts keep %variables% as written, so Restore puts back the exact text
        assert_eq!(split_loc_raw(r"%SystemRoot%\System32\shell32.dll,3"), (r"%SystemRoot%\System32\shell32.dll".into(), 3));
    }

    #[test]
    fn apply_and_restore_roundtrip() {
        // Made-up extension: lives only under HKCU and is removed again.
        let t = filetype_target(".glyphselftest");
        let b = apply(&t, "C:\\Windows\\System32\\imageres.dll,3").unwrap();
        assert_eq!(read(&t).as_deref(), Some("C:\\Windows\\System32\\imageres.dll,3"));
        restore(&t, &b).unwrap();
        assert_eq!(read(&t), None);
        let _ = root(false).delete_subkey(r"Software\Classes\.glyphselftest");
        // Folder icon via desktop.ini in a temp folder
        let dir = std::env::temp_dir().join("glyph-selftest");
        let _ = std::fs::create_dir_all(&dir);
        let ft = Target::Folder(dir.to_string_lossy().to_string());
        let b = apply(&ft, "C:\\Windows\\System32\\imageres.dll,4").unwrap();
        assert_eq!(read(&ft).as_deref(), Some("C:\\Windows\\System32\\imageres.dll,4"));
        assert!(folder_attrs(&dir.to_string_lossy()).unwrap() & FILE_ATTRIBUTE_READONLY.0 != 0, "Explorer needs the folder read-only");
        restore(&ft, &b).unwrap();
        assert!(!dir.join("desktop.ini").exists());
        assert_eq!(folder_attrs(&dir.to_string_lossy()).unwrap() & FILE_ATTRIBUTE_READONLY.0, 0, "Restore takes back the read-only mark it added");
        set_attrs(&dir, FILE_ATTRIBUTE_NORMAL.0);
        let _ = std::fs::remove_dir(&dir);
    }

    /// Sandboxed real write: style an icon, save a multi-size .ico, apply it to a throwaway
    /// %TEMP% folder exactly like Apply Icon does (no preview), check the files, then restore.
    #[test]
    fn sandboxed_real_write_styled_folder_icon() {
        use crate::iconedit::{self, IconStylizerProvider, LocalShader, Prep, Style, StyleRequest};
        let root = std::env::temp_dir().join(format!("glyph-sandbox-{}", std::process::id()));
        let folder = root.join("Styled Folder");
        std::fs::create_dir_all(&folder).unwrap();
        // 1. a styled icon from the built-in folder art
        let before = iconedit::preprocess(&crate::folderart::render(&Default::default(), 256), &Prep { squircle: true, shadow: 0.5, ..Default::default() });
        let small = image::imageops::resize(&before, 256, 256, image::imageops::FilterType::Lanczos3);
        let styled = LocalShader.stylize(&small, &StyleRequest { style: Style::Glass, strength: 0.8, accent: [10, 132, 255], prompt: String::new(), seed: 7, mono: false }).unwrap();
        let ico = root.join("styled.ico");
        iconedit::export_ico(&iconedit::finish(&styled, &Prep { shadow: 0.5, ..Default::default() }), &ico).unwrap();
        // 2. the .ico is real and multi-size
        let bytes = std::fs::read(&ico).unwrap();
        assert_eq!(&bytes[..4], &[0, 0, 1, 0], "ICO header");
        assert!(u16::from_le_bytes([bytes[4], bytes[5]]) >= 4, "several sizes inside");
        assert_eq!(image::load_from_memory(&bytes).unwrap().width(), 256);
        // 3. apply it for real
        let t = Target::Folder(folder.to_string_lossy().to_string());
        let loc = format!("{},0", ico.display());
        let backup = apply(&t, &loc).unwrap();
        let ini = folder.join("desktop.ini");
        assert!(ini.exists(), "desktop.ini written");
        assert_eq!(read(&t).as_deref(), Some(loc.as_str()));
        let (text, _) = ini_read(&folder.to_string_lossy());
        assert!(text.contains("[.ShellClassInfo]") && text.contains("IconResource="), "desktop.ini content: {text}");
        // 4. restore and clean up
        restore(&t, &backup).unwrap();
        assert!(!ini.exists(), "restore removes the desktop.ini it created");
        assert_eq!(read(&t), None);
        set_attrs(&folder, FILE_ATTRIBUTE_NORMAL.0);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn context_menu_registers_and_unregisters_cleanly() {
        // a scratch branch under HKCU stands in for Software\Classes, so the real menu is untouched
        let base = format!(r"Software\GlyphCtxTest{}", std::process::id());
        let exe = std::path::Path::new(r"C:\Tools\Glyph\glyph.exe");
        assert!(!context_menu_at(&base));
        set_context_menu_at(&base, true, exe).unwrap();
        assert!(context_menu_at(&base));
        let r = root(false);
        for k in CTX_KEYS {
            let menu = r.open_subkey(format!(r"{base}\{k}")).unwrap();
            assert_eq!(menu.get_value::<String, _>("").unwrap(), "Edit with Glyph");
            let cmd: String = r.open_subkey(format!(r"{base}\{k}\command")).unwrap().get_value("").unwrap();
            assert_eq!(cmd, r#""C:\Tools\Glyph\glyph.exe" --edit "%1""#);
        }
        set_context_menu_at(&base, true, exe).unwrap(); // idempotent
        set_context_menu_at(&base, false, exe).unwrap();
        assert!(!context_menu_at(&base));
        set_context_menu_at(&base, false, exe).unwrap(); // removing twice is fine
        let _ = r.delete_subkey_all(&base);
    }

    #[test]
    fn only_one_holder_of_the_instance_lock() {
        // a test-only name, so a Glyph running on this PC doesn't interfere
        let name = format!(r"Local\GlyphLockTest{}", std::process::id());
        assert!(named_lock(&name, std::time::Duration::ZERO), "first copy gets the lock");
        let t = std::time::Instant::now();
        assert!(!named_lock(&name, std::time::Duration::from_millis(500)), "a second copy is refused");
        assert!(t.elapsed() >= std::time::Duration::from_millis(500), "and it waited before giving up");
    }

    #[test]
    fn credential_manager_round_trip() {
        let t = format!("Glyph/test-{}", std::process::id());
        assert_eq!(cred_get(&t), None);
        if let Err(e) = cred_set(&t, "sk-test-123") {
            // CI runners may have no interactive logon session, hence no credential vault
            assert!(std::env::var("CI").is_ok(), "{e}");
            return;
        }
        assert_eq!(cred_get(&t).as_deref(), Some("sk-test-123"));
        cred_set(&t, "sk-new").unwrap();
        assert_eq!(cred_get(&t).as_deref(), Some("sk-new"), "Save replaces the old key");
        cred_clear(&t).unwrap();
        assert_eq!(cred_get(&t), None);
        cred_clear(&t).unwrap(); // clearing twice is fine
    }
}

#[cfg(test)]
mod env_tests {
    use super::*;

    #[test]
    fn env_vars_expand_like_windows_and_valid_shortcut_icons_count_as_present() {
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(expand(r"%SystemRoot%\System32"), format!(r"{root}\System32"));
        // an unknown name stays as written, and later variables still expand (the old loop stopped)
        assert_eq!(expand("%GLYPH_NO_SUCH_VAR%;%SystemRoot%"), format!("%GLYPH_NO_SUCH_VAR%;{root}"));
        assert_eq!(expand("plain"), "plain");
        // Shortcut repair: an env-var icon that exists is kept; a gone file is flagged
        assert!(!icon_file_missing(r"%SystemRoot%\System32\shell32.dll,3"));
        assert!(icon_file_missing(r"C:\glyph-definitely-missing\x.ico,0"));
        assert!(!icon_file_missing(""), "no icon file = the target's own icon, nothing to repair");
    }
}
