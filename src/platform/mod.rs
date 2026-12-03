//! Native desktop integration. The scanner, model, filters, and geometry do
//! not depend on these helpers, so a platform port can change its adapter.

use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
mod linux;
pub mod volumes;
#[cfg(target_os = "windows")]
pub(crate) mod window_placement;

#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod native;
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
#[path = "unix.rs"]
mod native;

pub const OPEN_SHORTCUT_LABEL: &str = if cfg!(target_os = "macos") {
    "Cmd+O"
} else {
    "Ctrl+O"
};

pub fn roots() -> Vec<PathBuf> {
    native::roots()
}

pub fn reveal(path: &Path, is_directory: bool) -> Result<(), String> {
    native::reveal_command(path, is_directory)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not reveal entry: {error}"))
}

pub fn attach_parent_console() {
    #[cfg(target_os = "windows")]
    native::attach_parent_console();
}

#[cfg(target_os = "windows")]
pub(crate) use native::request_foreground;

pub(crate) fn data_directory() -> Option<PathBuf> {
    #[cfg(any(feature = "diagnostics", feature = "screenshots"))]
    if let Some(directory) = std::env::var_os("SPACE_SNIFFER_TEST_DATA") {
        return Some(directory.into());
    }
    #[cfg(target_os = "windows")]
    {
        // Keep the storage location used by the existing software host.
        std::env::var_os("APPDATA").map(|path| PathBuf::from(path).join("Space Sniffer/data"))
    }
    #[cfg(not(target_os = "windows"))]
    eframe::storage_dir("space-sniffer")
}

pub(crate) enum MotionPreference {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    System,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    Desktop(std::sync::mpsc::Receiver<bool>),
    #[cfg(feature = "diagnostics")]
    Test(bool),
}

impl MotionPreference {
    pub(crate) fn read() -> Self {
        #[cfg(feature = "diagnostics")]
        match std::env::var("SPACE_SNIFFER_TEST_REDUCED_MOTION").as_deref() {
            Ok("on") => return Self::Test(true),
            Ok("off") => return Self::Test(false),
            _ => {}
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            Self::System
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            let _ = std::thread::Builder::new()
                .name("desktop-motion".into())
                .spawn(move || {
                    let _ = send.send(native::reduce_motion());
                });
            Self::Desktop(receive)
        }
    }

    pub(crate) fn allows_animation(&self) -> bool {
        match self {
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            Self::System => !native::reduce_motion(),
            // A busy or unavailable desktop service should never delay the app or force motion.
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            Self::Desktop(result) => result.try_recv() == Ok(false),
            #[cfg(feature = "diagnostics")]
            Self::Test(reduced) => !reduced,
        }
    }
}
