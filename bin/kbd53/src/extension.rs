//! Only an explicit user action can install or remove the GNOME companion.
//! Never change other extensions, the global switch or the keyboard sources.

mod files;

use kbd53_i18n::{tr, tr_format};
use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::Command;

use kbd53_linux::layout::gnome::extension_active;

const UUID: &str = "kbd53@kbd53.local";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .contains("gnome")
}

pub fn status() {
    let active = extension_active();
    // The GTK client relies on the exact single-line response.
    println!("OK {}", if active { "on" } else { "off" });
    if active && io::stderr().is_terminal() {
        if let Ok(info) = Command::new("gnome-extensions")
            .env("LC_ALL", "C")
            .args(["info", UUID])
            .output()
        {
            if let Some(path) = active_path(&info.stdout) {
                eprintln!(
                    "{}",
                    tr_format!(
                        "GNOME загрузил расширение из {}",
                        "GNOME loaded the extension from {}",
                        path.display()
                    )
                );
            }
        }
    }
}

fn active_path(info: &[u8]) -> Option<&Path> {
    let path = std::str::from_utf8(info)
        .ok()?
        .lines()
        .find_map(|line| line.trim().strip_prefix("Path:"))?
        .trim();
    (Path::new(path).is_absolute() && !path.chars().any(char::is_control))
        .then_some(Path::new(path))
}

/// Returns `Ok(true)` when signing out and back in is required for Shell to load it.
pub fn enable() -> Result<bool> {
    if !is_gnome() {
        return Err(tr(
            "Для включения расширения войдите в сеанс GNOME.",
            "Sign in to a GNOME session to enable the extension.",
        )
        .into());
    }
    let changed = files::install()?;
    let live = set_enabled(true)?;
    let relogin = changed || !live;
    if relogin {
        // GNOME Shell can keep the previously loaded code even after a
        // successful enable call when switching between user and system paths.
        println!("{}",tr("Выйдите из сеанса и войдите снова, чтобы GNOME загрузил актуальную версию расширения kbd53. Если значок не появился, проверьте, разрешены ли расширения GNOME.", "Sign out and back in to load the updated kbd53 extension. If its icon is missing, make sure GNOME extensions are allowed."));
    } else {
        println!(
            "{}",
            tr(
                "Расширение kbd53 включено. Если служба уже работала, перезапустите её.",
                "The kbd53 extension is enabled. Restart the service if it was already running."
            )
        );
    }
    Ok(relogin)
}

pub fn disable() -> Result<()> {
    if is_gnome() {
        if set_enabled(false)? {
            println!(
                "{}",
                tr("Расширение kbd53 отключено.", "The kbd53 extension is off.")
            );
        } else {
            println!(
                "{}",
                tr(
                    "После повторного входа в GNOME расширение kbd53 будет отключено.",
                    "The kbd53 extension will turn off next time you sign in to GNOME."
                )
            );
        }
    } else {
        println!("{}",tr("Сеанс GNOME не найден. Чтобы отключить расширение в настройках GNOME, повторите `kbd53 extension --disable` в этом сеансе.", "No GNOME session found. Run `kbd53 extension --disable` in GNOME to disable the extension there."));
    }
    let user = files::user_path()?;
    if files::remove(&user)? {
        println!(
            "{}",
            tr_format!(
                "Пользовательская копия удалена из {}",
                "Removed the user copy from {}",
                user.display()
            )
        );
    } else {
        println!(
            "{}",
            tr(
                "Пользовательской копии расширения нет.",
                "There is no user copy of the extension."
            )
        );
    }
    Ok(())
}

/// Return true when the running Shell has already applied the change.
fn set_enabled(enable: bool) -> Result<bool> {
    let action = if enable { "enable" } else { "disable" };
    let applied = Command::new("gnome-extensions")
        .args([action, UUID])
        .output()
        .is_ok_and(|out| out.status.success());
    if applied && extension_active() == enable {
        return Ok(true);
    }

    // Shell may not have discovered the UUID yet. Use Gio's typed string
    // arrays rather than parsing or replacing unrelated GSettings values.
    let result = Command::new("/usr/bin/python3")
        .args([
            "-I",
            "-c",
            r#"
from gi.repository import Gio
import sys
uuid, action = sys.argv[1:]
enabled = action == "enable"
settings = Gio.Settings.new("org.gnome.shell")
for key, wanted in (("disabled-extensions", not enabled), ("enabled-extensions", enabled)):
    ids = settings.get_strv(key)
    if (uuid in ids) != wanted:
        ids = ids + [uuid] if wanted else [item for item in ids if item != uuid]
        if not settings.set_strv(key, ids):
            raise SystemExit(1)
Gio.Settings.sync()
"#,
            UUID,
            action,
        ])
        .output()
        .map_err(|e| {
            tr_format!(
                "Не удалось запустить Python для настройки GNOME — {e}",
                "Could not run Python to configure GNOME. {e}"
            )
        })?;
    if !result.status.success() {
        return Err(tr(
            "Не удалось изменить настройки GNOME. Проверьте kbd53 в приложении «Расширения».",
            "Could not update GNOME settings. Check kbd53 in the Extensions app.",
        )
        .into());
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn cli_keeps_the_default_action_and_disallows_conflicting_flags() {
        for args in [vec![], vec!["--disable"], vec!["--status"]] {
            assert!(
                crate::Cli::try_parse_from(["kbd53", "extension"].into_iter().chain(args)).is_ok()
            );
        }
        assert!(
            crate::Cli::try_parse_from(["kbd53", "extension", "--status", "--disable"]).is_err()
        );
    }

    #[test]
    fn status_uses_the_shells_path_and_rejects_control_characters() {
        assert_eq!(
            active_path(b"  Name: kbd53\n  Path: /home/a b/extensions/kbd53@kbd53.local\n"),
            Some(Path::new("/home/a b/extensions/kbd53@kbd53.local"))
        );
        assert_eq!(active_path(b"Path: relative\n"), None);
        assert_eq!(active_path(b"Path: /tmp/\x1b[2J"), None);
    }
}
