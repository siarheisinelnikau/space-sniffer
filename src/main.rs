#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod app_updates;
mod instance;
mod platform;
mod settings;
#[cfg(target_os = "windows")]
mod software_host;
mod splash;
#[cfg(all(feature = "diagnostics", target_os = "windows"))]
mod startup_record;

use std::{path::PathBuf, sync::atomic::AtomicBool};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some((args, cleanup)) =
        space_sniffer::updater::route_arguments(std::env::args_os().skip(1).collect())?
    else {
        return Ok(());
    };
    if args
        .first()
        .is_some_and(|arg| arg.to_string_lossy().starts_with('-'))
    {
        // A GUI launch should not create a console. Explicit CLI commands
        // attach to the caller's console; inherited redirected handles work
        // even when there is no console to attach to.
        platform::attach_parent_console();
    }
    if args
        .first()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "Space Sniffer\n\n  space-sniffer [PATH]        Open the app and watch PATH for live changes\n  space-sniffer --scan PATH   Print a disk usage summary\n  space-sniffer --help        Show this help\n\nChoose a drive or folder to begin. File changes update the map automatically."
        );
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "--scan") {
        if args.len() != 2 {
            return Err("Usage: space-sniffer --scan PATH".into());
        }
        let tree =
            space_sniffer::scanner::scan_path(&PathBuf::from(&args[1]), &AtomicBool::new(false))?;
        println!(
            "{}\n{} · {} files · {} folders · {} skipped · {} links",
            tree.nodes[tree.root].path.display(),
            space_sniffer::format_bytes(tree.nodes[tree.root].size),
            tree.stats.files,
            tree.stats.directories,
            tree.stats.skipped,
            tree.stats.symlinks
        );
        for &id in tree.nodes[tree.root].children.iter().take(20) {
            println!(
                "{:>12}  {}",
                space_sniffer::format_bytes(tree.nodes[id].size),
                tree.nodes[id].name
            );
        }
        return Ok(());
    }
    if args.len() > 1
        || args
            .first()
            .is_some_and(|arg| arg.to_string_lossy().starts_with('-'))
    {
        return Err("Usage: space-sniffer [PATH] or space-sniffer --scan PATH".into());
    }
    let path = args.first().map(PathBuf::from);
    #[cfg(target_os = "windows")]
    if (app::capture_requested()
        || (cfg!(feature = "diagnostics")
            && std::env::var_os("SPACE_SNIFFER_STARTUP_RECORD_TO").is_some()))
        && std::env::var_os("SPACE_SNIFFER_TEST_DATA").is_none()
    {
        return Err("Capture requires an isolated SPACE_SNIFFER_TEST_DATA directory".into());
    }
    let data =
        platform::data_directory().ok_or("Could not locate Space Sniffer's data directory")?;
    let Some(primary) = instance::claim(&data, path.as_deref())? else {
        return Ok(());
    };
    let motion = platform::MotionPreference::read();
    #[cfg(target_os = "windows")]
    software_host::run(path, cleanup, &primary.mailbox, motion)?;
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cleanup;
        run_gpu(path, primary.mailbox.clone(), motion)?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn run_gpu(
    path: Option<PathBuf>,
    mailbox: PathBuf,
    motion: platform::MotionPreference,
) -> Result<(), Box<dyn std::error::Error>> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Space Sniffer")
            .with_app_id("space-sniffer")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([800.0, 520.0])
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Space Sniffer",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let mailbox = instance::Mailbox::watch(mailbox, move || {
                ctx.request_repaint_after(std::time::Duration::from_millis(1));
            })?;
            Ok(Box::new(
                app::App::new(&cc.egui_ctx, cc.storage, path)
                    .with_mailbox(mailbox)
                    .with_splash(motion),
            ))
        }),
    )?;
    Ok(())
}

fn app_icon() -> eframe::egui::IconData {
    let mark = image::load_from_memory_with_format(
        include_bytes!("../assets/mark.png"),
        image::ImageFormat::Png,
    )
    .expect("Bundled application mark must decode")
    .into_rgba8();
    eframe::egui::IconData {
        width: mark.width(),
        height: mark.height(),
        rgba: mark.into_raw(),
    }
}
