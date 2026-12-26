//! Read-only Linux diagnostics and the explicit, privileged part of configure.

#![cfg(target_os = "linux")]

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::process::{Command, Stdio};

use kbd53_config::Config;
use kbd53_core::Layout;
use kbd53_i18n::{tr, tr_format};
use kbd53_linux::{layout, EvdevReader};
use kbd53_platform::PlatformError;

use crate::{dictionary, sources};

const RULE_PATH: &str = "/etc/udev/rules.d/99-kbd53-uinput.rules";
const RULE: &[u8] = include_bytes!("../../../packaging/udev/99-kbd53-uinput.rules");

fn say(ru: &str, en: &str) {
    println!("{}", tr(ru, en));
}

fn ibus_limits() {
    say(
        "  Без расширения GNOME нужны ровно две раскладки XKB и никаких других источников. Определить приложение нельзя.",
        "  Without the extension, GNOME requires exactly two XKB layouts and no other input sources. App IDs are unavailable.",
    );
}

fn keyboards() -> io::Result<usize> {
    EvdevReader::count_keyboards().map_err(|error| match error {
        PlatformError::Io { source, .. } => source,
        PlatformError::PermissionDenied(msg) => io::Error::new(ErrorKind::PermissionDenied, msg),
        other => io::Error::other(other.to_string()),
    })
}

fn uinput() -> io::Result<()> {
    // Match UinputInjector's open flags without creating a virtual keyboard.
    OpenOptions::new().write(true).open("/dev/uinput").map(drop)
}

fn desktop_layouts(cfg: &Config) -> Result<Vec<Layout>, PlatformError> {
    let mut desktop = layout::create()?;
    println!(
        "{} — {}",
        tr("Управление раскладкой", "Layout control"),
        desktop.method
    );
    if desktop.method == "GNOME shortcut + IBus" {
        ibus_limits();
        say(
            "  Для определения приложения и прямого переключения раскладок выполните `kbd53 extension` и перезапустите kbd53.",
            "  To identify apps and switch layouts directly, run `kbd53 extension` and restart kbd53.",
        );
    } else if desktop.method == "X11 XKB" {
        say(
            "  В X11 протокол XKB поддерживает до четырёх групп раскладок.",
            "  XKB supports up to four layout groups on X11.",
        );
    }
    let x11 =
        desktop.method == "X11 XKB" || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("x11");
    if x11 && cfg.apps.remember_layout {
        say(
            "  В X11 kbd53 не запоминает раскладки приложений. Переключение может произойти уже после первой буквы. Проверьте настройки рабочего стола.",
            "  kbd53 leaves layout memory off on X11. A late switch could change the layout after you start typing. Check your desktop settings.",
        );
    }
    if !desktop.window.has_panel() || x11 {
        say(
            "  Проверка полей паролей недоступна. Перед вводом пароля включите паузу.",
            "  Password field detection is unavailable. Pause kbd53 before typing a password.",
        );
    }
    let layouts = desktop.layout.list()?;
    let current = desktop.layout.current()?;
    let active = layouts.iter().find(|l| l.id == current).ok_or_else(|| {
        PlatformError::Unavailable(
            tr(
                "текущая раскладка не найдена в списке",
                "current layout missing from the list",
            )
            .into(),
        )
    })?;
    let names = layouts
        .iter()
        .map(|l| l.display_name.as_str())
        .collect::<Vec<_>>();
    println!(
        "{}",
        tr_format!(
            "Раскладки — {}. Текущая — {}.",
            "Layouts — {}. Current layout — {}.",
            names.join(", "),
            active.display_name
        )
    );
    let described = sources::describe(&layouts, Some(current), cfg);
    for line in sources::summary(&described, cfg).lines() {
        println!("  {line}");
    }
    if layouts.len() < 2 {
        return Err(PlatformError::Unavailable(
            tr("добавьте вторую раскладку XKB", "add a second XKB layout").into(),
        ));
    }
    if desktop.window.focus()?.restricted {
        say(
            "  Сейчас ввод защищён или сеанс неактивен. Исправления временно отключены.",
            "  Input is protected or the session is inactive. Corrections are temporarily disabled.",
        );
    }
    Ok(layouts)
}

fn gnome_fallback_diagnostics(cfg: &Config) {
    let wayland = std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland");
    let gnome = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
        desktop
            .split(':')
            .any(|part| part.eq_ignore_ascii_case("GNOME"))
    });
    if !wayland && !gnome {
        return;
    }
    match layout::gnome::source_info() {
        Ok(info) => {
            if info.total > info.layouts.len() {
                println!("{}", tr_format!(
                    "  В GNOME найдено источников — {}, пригодных раскладок XKB — {}. Другие источники пропускаются.",
                    "  GNOME input sources — {}. Usable XKB layouts — {}. Other sources are skipped.",
                    info.total,
                    info.layouts.len()
                ));
            }
            if !info.layouts.is_empty() {
                let described = sources::describe(&info.layouts, None, cfg);
                for line in sources::summary(&described, cfg).lines() {
                    println!("  {line}");
                }
            }
            if wayland && !info.extension_active {
                if info.needs_extension() && info.total == 2 {
                    say(
                        "  Для проверки активной раскладки в этой версии GNOME нужно расширение.",
                        "  This version of GNOME needs the extension to confirm the active layout.",
                    );
                } else {
                    ibus_limits();
                }
                say(
                    "  Выполните `kbd53 extension`. При первой установке выйдите из сеанса и войдите снова. Затем перезапустите kbd53d.",
                    "  Run `kbd53 extension`. On first installation, log out and back in. Then restart kbd53d.",
                );
            } else if info.layouts.len() < 2 {
                say(
                    "  Добавьте минимум две раскладки XKB в Настройках GNOME → Клавиатура.",
                    "  Add at least two XKB layouts in GNOME Settings → Keyboard.",
                );
            } else if info.extension_active {
                say(
                    "  Расширение отвечает. Выполните `kbd53 extension --status` и перезапустите kbd53d.",
                    "  The extension is responding. Run `kbd53 extension --status` and restart kbd53d.",
                );
            }
        }
        Err(error) => {
            println!(
                "  {} — {error}.",
                tr(
                    "Не удалось прочитать источники GNOME",
                    "Could not read GNOME input sources"
                )
            );
        }
    }
}

/// Inspect the same devices, desktop and dictionary sources used at startup.
/// No key events are read, injected or generated by this command.
pub fn doctor(cfg: &Config) -> bool {
    let mut ready = true;
    match keyboards() {
        Ok(0) => {
            say(
                "Клавиатура не найдена. Подключите клавиатуру и повторите диагностику.",
                "No keyboard found. Connect a keyboard and run `kbd53 doctor` again.",
            );
            ready = false;
        }
        Ok(n) => println!("{} — {n}.", tr("Доступно клавиатур", "Available keyboards")),
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            say(
                "Нет доступа к клавиатуре. Выполните `kbd53 configure`.",
                "Keyboard access denied. Run `kbd53 configure`.",
            );
            ready = false;
        }
        Err(e) => {
            println!(
                "{} — {e}.",
                tr(
                    "Не удалось прочитать список устройств /dev/input",
                    "Could not list devices in /dev/input"
                )
            );
            ready = false;
        }
    }
    match uinput() {
        Ok(()) => say(
            "/dev/uinput доступен для записи.",
            "/dev/uinput is writable.",
        ),
        Err(e) => {
            println!(
                "{}",
                tr_format!(
                    "Не удалось открыть /dev/uinput для записи — {e}. Выполните `kbd53 configure`.",
                    "Could not open /dev/uinput for writing — {e}. Run `kbd53 configure`."
                )
            );
            ready = false;
        }
    }
    let layouts = match desktop_layouts(cfg) {
        Ok(layouts) => layouts,
        Err(e) => {
            println!(
                "{} — {e}.",
                tr(
                    "Не удалось получить раскладки",
                    "Could not read keyboard layouts"
                )
            );
            gnome_fallback_diagnostics(cfg);
            say(
                "  Нужны минимум две раскладки XKB в сеансе X11 или GNOME на Wayland. В GNOME включите расширение командой `kbd53 extension`.",
                "  Add at least two XKB layouts in X11 or GNOME on Wayland. On GNOME, run `kbd53 extension` to enable the extension.",
            );
            ready = false;
            Vec::new()
        }
    };

    let dirs = dictionary::default_dirs();
    let mut matched = false;
    for lang in &cfg.rules.dictionaries {
        match dictionary::source_summary(lang, &dirs) {
            Some(mut source) => {
                // Translate the leading label only. Paths may contain the same words.
                if source.starts_with("built-in") {
                    source.replace_range(.."built-in".len(), tr("встроенный", "built-in"));
                }
                println!("{} {lang} — {source}.", tr("Словарь", "Dictionary"));
                matched |= layouts.iter().any(|l| &l.language == lang);
            }
            None => println!(
                "{}",
                tr_format!(
                    "Словарь {lang} не найден. Автоисправление по словарю недоступно.",
                    "No dictionary found for {lang}. Dictionary-based correction is unavailable."
                )
            ),
        }
    }
    if !layouts.is_empty() && !matched {
        say(
            "Нет словарей для установленных раскладок. Проверьте список rules.dictionaries.",
            "No dictionaries match the installed layouts. Check rules.dictionaries.",
        );
        ready = false;
    }
    ready
}

fn id(args: &[&str]) -> Result<String, String> {
    let result = Command::new("id")
        .args(args)
        .output()
        .map_err(|e| tr_format!("Не удалось запустить id — {e}", "Could not run id — {e}"))?;
    if !result.status.success() {
        return Err(tr_format!(
            "Не удалось определить учётную запись — {}",
            "Could not identify the user account — {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    String::from_utf8(result.stdout)
        .map(|s| s.trim_end().to_owned())
        .map_err(|_| {
            tr(
                "Не удалось прочитать ответ id в UTF-8",
                "Could not read the output of id as UTF-8",
            )
            .into()
        })
}

fn sudo(args: &[&str], input: Option<&[u8]>) -> Result<(), String> {
    let mut cmd = Command::new("sudo");
    cmd.arg("--").args(args);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(|e| {
        tr_format!(
            "Не удалось запустить sudo — {e}",
            "Could not run sudo — {e}"
        )
    })?;
    let written = match (input, child.stdin.take()) {
        (Some(data), Some(mut stdin)) => stdin.write_all(data),
        (Some(_), None) => Err(io::Error::other(tr(
            "канал ввода недоступен",
            "standard input unavailable",
        ))),
        _ => Ok(()),
    };
    let status = child.wait().map_err(|e| {
        tr_format!(
            "Не удалось дождаться sudo — {e}",
            "Could not wait for sudo to finish — {e}"
        )
    })?;
    if !status.success() {
        return Err(tr_format!(
            "Команда sudo {} завершилась с ошибкой ({status})",
            "sudo {} failed ({status})",
            args[0]
        ));
    }
    written.map_err(|e| {
        tr_format!(
            "Не удалось передать правило udev — {e}",
            "Could not send the udev rule — {e}"
        )
    })
}

fn configure_uinput() -> Result<(), String> {
    match fs::symlink_metadata(RULE_PATH) {
        Ok(meta) => {
            if !meta.is_file()
                || fs::read(RULE_PATH).map_err(|e| format!("{RULE_PATH} — {e}"))? != RULE
            {
                return Err(tr_format!(
                    "В {RULE_PATH} уже есть другое правило. Файл оставлен без изменений.",
                    "A different rule already exists at {RULE_PATH}. The file was left unchanged."
                ));
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Publish a complete file atomically. A concurrent file or symlink at
            // the destination makes ln fail without replacing or following it.
            const INSTALL: &str = r#"set -eu
tmp=$(mktemp "$1.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
cat > "$tmp"
test -s "$tmp"
chmod 0644 "$tmp"
ln -T -- "$tmp" "$1"
"#;
            println!(
                "{} {RULE_PATH}.",
                tr("Устанавливаю правило", "Installing udev rule")
            );
            sudo(&["sh", "-c", INSTALL, "kbd53", RULE_PATH], Some(RULE))?;
        }
        Err(e) => {
            return Err(tr_format!(
                "Не удалось прочитать {RULE_PATH} — {e}",
                "Could not read {RULE_PATH} — {e}"
            ))
        }
    }
    sudo(&["udevadm", "control", "--reload"], None)?;
    sudo(
        &[
            "udevadm",
            "trigger",
            "--action=add",
            "--subsystem-match=misc",
            "--sysname-match=uinput",
            "--settle",
        ],
        None,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InputGroup {
    Active,
    PendingRelogin,
    Missing,
}

// Query both the running session and the account database. NSS can
// supply groups that are absent from the local group file.
fn input_group(
    user: &str,
    lookup: impl Fn(&[&str]) -> Result<String, String>,
) -> Result<InputGroup, String> {
    let member = |groups: &str| groups.split_whitespace().any(|g| g == "input");
    if member(&lookup(&["-Gn"])?) {
        Ok(InputGroup::Active)
    } else if member(&lookup(&["-Gn", "--", user])?) {
        Ok(InputGroup::PendingRelogin)
    } else {
        Ok(InputGroup::Missing)
    }
}

/// Explain a failed launch without showing raw service output. This
/// runs on the control worker and never requests privileges.
pub fn startup_failure_hint() -> &'static str {
    failure_hint(keyboards(), uinput(), || {
        id(&["-un"])
            .and_then(|user| input_group(&user, id))
            .unwrap_or(InputGroup::Missing)
    })
}

fn failure_hint(
    keyboards: io::Result<usize>,
    output: io::Result<()>,
    membership: impl FnOnce() -> InputGroup,
) -> &'static str {
    if matches!(keyboards, Ok(0)) {
        return tr(
            "Клавиатура не найдена. Подключите её и нажмите «Запустить».",
            "No keyboard found. Connect a keyboard and click Start.",
        );
    }
    if matches!(&output, Err(e) if e.kind() == ErrorKind::NotFound) {
        return tr(
            "Нет /dev/uinput. Нажмите «Настроить» для загрузки модуля.",
            "Missing /dev/uinput. Click Set up to load the module.",
        );
    }
    if matches!(keyboards.and(output), Err(e) if e.kind() == ErrorKind::PermissionDenied) {
        return match membership() {
            InputGroup::PendingRelogin => tr(
                "Группа input ещё не активна. Полностью выйдите из сеанса и войдите снова.",
                "The input group is pending. Sign out completely and sign back in.",
            ),
            InputGroup::Active => tr(
                "Группа input активна, но доступа нет. Проверьте правила udev в «Диагностике».",
                "Access denied with the input group active. Check udev rules and run Diagnostics.",
            ),
            InputGroup::Missing => tr(
                "Нет доступа к устройствам ввода. Нажмите «Настроить» или выполните kbd53 configure.",
                "Device access denied. Click Set up or run kbd53 configure.",
            ),
        };
    }
    tr(
        "Не удалось запустить службу. Проверьте раскладки и откройте «Диагностику».",
        "Could not start service. Check your keyboard layouts and open Diagnostics.",
    )
}

/// Called only on an explicit request to configure device permissions.
/// Returns `Ok(true)` when signing out and back in is required to activate `input`.
pub fn configure_permissions() -> Result<bool, String> {
    let user = id(&["-un"])?;
    if user.is_empty() || user.starts_with('-') || user == "root" {
        return Err(tr(
            "Запустите `kbd53 configure` от обычного пользователя без sudo.",
            "Run `kbd53 configure` as a regular user without sudo.",
        )
        .into());
    }
    let need_keyboard = match keyboards() {
        Ok(0) => {
            say(
                "Клавиатура не найдена. После подключения выполните `kbd53 doctor`.",
                "No keyboard found. Connect one and run `kbd53 doctor`.",
            );
            false
        }
        Ok(_) => false,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => true,
        Err(e) => {
            return Err(tr_format!(
                "Не удалось проверить /dev/input — {e}",
                "Could not check /dev/input — {e}"
            ))
        }
    };
    let mut access = uinput();
    if matches!(&access, Err(e) if e.kind() == ErrorKind::NotFound) {
        say("Загружаю модуль uinput.", "Loading the uinput module.");
        sudo(&["modprobe", "uinput"], None)?;
        // Let existing udev rules apply before deciding whether a new one
        // is necessary. A system without udev may still provide direct access.
        let _ = Command::new("udevadm")
            .args(["settle", "--timeout=5"])
            .status();
        access = uinput();
    }
    if matches!(&access, Err(e) if e.kind() == ErrorKind::PermissionDenied) {
        configure_uinput()?;
        access = uinput();
    }
    match access {
        Ok(()) if !need_keyboard => {
            say(
                "Дополнительные права на устройства не требуются.",
                "No additional device permissions are needed.",
            );
            return Ok(false);
        }
        Err(e) if e.kind() != ErrorKind::PermissionDenied => {
            return Err(tr_format!(
                "Не удалось открыть /dev/uinput — {e}",
                "Could not open /dev/uinput — {e}"
            ));
        }
        _ => {}
    }

    let group = input_group(&user, id)?;
    if group == InputGroup::Active {
        return Err(tr(
            "Группа input уже активна, но доступ к устройствам закрыт. Проверьте правила udev и выполните `kbd53 doctor`.",
            "Device access is still denied with the input group active. Check the udev rules and run `kbd53 doctor`.",
        ).into());
    }
    if group == InputGroup::Missing {
        println!("{}", tr_format!(
            "Добавляю {user} в группу input. Она даёт доступ к событиям всех клавиатур, включая ввод паролей.",
            "Adding {user} to the input group. This grants access to keystrokes from all keyboards, including passwords."
        ));
        sudo(&["usermod", "-aG", "input", &user], None)?;
    }
    say(
        "Полностью выйдите из сеанса и войдите снова, чтобы применить группу input. Затем выполните `kbd53 doctor`.",
        "Log out completely and log back in to activate the input group. Then run `kbd53 doctor`.",
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_membership_is_distinct_from_the_running_session() {
        for (session, account, expected) in [
            ("users input video", "", InputGroup::Active),
            ("users", "users input", InputGroup::PendingRelogin),
            ("users", "users input-test", InputGroup::Missing),
        ] {
            let group = input_group("tester", |args| match args {
                ["-Gn"] => Ok(session.to_owned()),
                ["-Gn", "--", "tester"] => Ok(account.to_owned()),
                _ => panic!("unexpected lookup"),
            });
            assert_eq!(group, Ok(expected));
        }
        assert!(input_group("tester", |_| Err("lookup error".into())).is_err());
    }

    #[test]
    fn permission_errors_distinguish_setup_pending_login_and_broken_rules() {
        for (group, marker) in [
            (InputGroup::Missing, "kbd53 configure"),
            (InputGroup::Active, "udev"),
            (
                InputGroup::PendingRelogin,
                tr("войдите снова", "sign back in"),
            ),
        ] {
            let denied = || io::Error::new(ErrorKind::PermissionDenied, "private");
            for hint in [
                failure_hint(Err(denied()), Ok(()), || group),
                failure_hint(Ok(1), Err(denied()), || group),
            ] {
                assert!(hint.contains(marker));
                assert!(!hint.contains("private"));
            }
        }
    }

    #[test]
    fn other_startup_failures_skip_group_lookups() {
        let unused = || panic!("unexpected group check");
        let unplugged = failure_hint(Ok(0), Ok(()), unused);
        assert!(unplugged.contains(tr("Клавиатура", "keyboard")));
        let missing = failure_hint(Ok(1), Err(ErrorKind::NotFound.into()), unused);
        assert!(missing.contains("/dev/uinput"));
        let unknown = failure_hint(Ok(1), Ok(()), unused);
        assert!(unknown.contains(tr("Диагностик", "Diagnostics")));
    }
}
