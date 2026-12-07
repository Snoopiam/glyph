#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Glyph — a free, open-source icon customizer for Windows.

mod actions;
mod ai;
mod app;
mod brand;
mod bridge;
mod catalog;
mod folderart;
mod iconedit;
mod mcp;
mod pages;
mod quicklook;
mod registry;
mod settings;
mod state;
mod studio;
mod theme;
mod winsys;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let minimized = args.iter().any(|a| a == "--minimized");
    let arg = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();

    if let Some(out) = arg("--export-icon") {
        // packaging: the app icon (faceted sapphire G) as a multi-size .ico for the installer
        attach_console();
        let res = folderart::save_ico_sizes(&brand::app_icon(256), &crate::iconedit::ICO_SIZES, std::path::Path::new(&out));
        if let Err(e) = &res {
            eprintln!("{e}");
        }
        std::process::exit(i32::from(res.is_err()));
    }
    if args.iter().any(|a| a == "--mcp") {
        std::process::exit(bridge::mcp_main());
    }
    if let Some(text) = arg("--run") {
        // automation scripts: send one Action Code to the running app and print the JSON answer
        attach_console();
        let res = actions::Cmd::parse(&text).and_then(|c| bridge::call(&c)?);
        match res {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        std::process::exit(0);
    }
    // glyph:// links and Explorer's "Edit with Glyph": hand to the running app, or start it
    // with the command queued
    let link = arg("--uri").map(|u| actions::Cmd::parse(&u)).or_else(|| arg("--edit").map(|p| Ok(actions::Cmd::new("editor.load").with("path", p))));
    // a link that doesn't parse still opens Glyph, which says what was wrong (not silently dropped)
    let startup = match link {
        Some(Ok(cmd)) => match bridge::call_link(&cmd) {
            Ok(_) => std::process::exit(0),
            Err(_) => Some(Ok(cmd)),
        },
        Some(Err(e)) => Some(Err(e)),
        None => None,
    };

    // one Glyph at a time: a second copy would keep its own list of changes and overwrite the
    // first one's backups when it saves. Bring the open window forward instead.
    if shot.is_none() {
        let wait = if args.iter().any(|a| a == winsys::AFTER_RESTART) { std::time::Duration::from_secs(15) } else { std::time::Duration::ZERO };
        if !winsys::single_instance(wait) {
            winsys::show_running_glyph();
            std::process::exit(0);
        }
    }

    let icon = brand::app_icon(64);
    let mut vp = egui::ViewportBuilder::default().with_title(brand::TITLE).with_inner_size([1440.0, 900.0]).with_min_inner_size([980.0, 640.0]).with_decorations(false).with_icon(egui::IconData {
        rgba: icon.into_raw(),
        width: 64,
        height: 64,
    });
    // layout checks: `--size 1024x700` opens the window at that inner size
    if let Some((w, h)) = arg("--size").and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))) {
        vp = vp.with_inner_size([w, h]);
    }
    if shot.is_some() {
        // Never steal focus during automated checks; draw behind other windows.
        vp = vp.with_active(false);
        #[cfg(windows)]
        {
            vp = vp.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let options = eframe::NativeOptions { viewport: vp, persist_window: shot.is_none(), ..Default::default() };
    eframe::run_native(
        "Glyph",
        options,
        Box::new(move |cc| {
            if minimized && shot.is_none() {
                cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            Ok(Box::new(app::App::new(cc, shot, startup)))
        }),
    )
}

#[cfg(windows)]
fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
