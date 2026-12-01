use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn reduce_motion() -> bool {
    // GNOME on supported Ubuntu versions may predate the portal's reduced-motion key.
    let gnome = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if gnome
        .split(':')
        .any(|name| matches!(name, "gnome" | "ubuntu"))
        && let Ok(result) = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .output()
        && result.status.success()
    {
        return result.stdout.starts_with(b"false");
    }
    let result = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "1",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "reduced-motion",
        ])
        .output();
    result.map_or(true, |result| {
        !result.status.success()
            || !result
                .stdout
                .windows(b"uint32 0".len())
                .any(|part| part == b"uint32 0")
    })
}

pub(super) fn roots() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/")];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        if !roots.contains(&home) {
            roots.push(home);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let mut mounts: Vec<_> = super::linux::mounts()
            .into_iter()
            .filter(|v| v.shortcut)
            .map(|v| v.mount)
            .collect();
        mounts.sort();
        for mount in mounts {
            if !roots.contains(&mount) {
                roots.push(mount);
            }
        }
    }
    roots
}

pub(super) fn reveal_command(path: &Path, is_directory: bool) -> Command {
    let mut command = Command::new("xdg-open");
    command.arg(if is_directory {
        path
    } else {
        path.parent().unwrap_or(path)
    });
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_opener_receives_the_containing_directory_without_a_shell() {
        let path = Path::new("/sample folder/a;$(literal).txt");
        let command = reveal_command(path, false);
        assert_eq!(command.get_program(), "xdg-open");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [path.parent().unwrap().as_os_str()]
        );
        let command = reveal_command(path.parent().unwrap(), true);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [path.parent().unwrap().as_os_str()]
        );
    }
}
