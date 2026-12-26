//! A per-user LaunchAgent for the next graphical login. No launchctl or
//! immediate process start is needed when changing the preference.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use kbd53_i18n::{tr, tr_format};
use kbd53_platform::{AutoLaunch, PlatformError};

const LABEL: &str = "io.github.kbd53.ui";
const UI: &str = "kbd53-ui";
const MAX_PLIST: u64 = 64 * 1024;

pub struct LoginItem {
    home: PathBuf,
    ui: PathBuf,
    config: Option<PathBuf>,
}

impl LoginItem {
    pub fn new() -> Result<Self, PlatformError> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                PlatformError::Unavailable(
                    tr("Не задан абсолютный путь HOME", "Missing absolute HOME").into(),
                )
            })?;
        let ui = std::env::current_exe()
            .map_err(|e| PlatformError::io("resolve kbd53-ui", e))?
            .with_file_name(UI);
        Ok(Self {
            home,
            ui,
            config: None,
        })
    }

    pub fn with_config(mut self, config: Option<&Path>) -> Result<Self, PlatformError> {
        if let Some(path) = config {
            let path =
                std::path::absolute(path).map_err(|e| PlatformError::io("resolve config", e))?;
            xml_path(&path)?;
            self.config = Some(path);
        } else {
            self.config = None;
        }
        Ok(self)
    }

    fn path(&self) -> Result<PathBuf, PlatformError> {
        let mut path = self.home.clone();
        for dir in ["Library", "LaunchAgents"] {
            path.push(dir);
            match fs::symlink_metadata(&path) {
                Ok(meta) if !meta.is_dir() || !owned(&meta) => return Err(unmanaged()),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(PlatformError::io("inspect LaunchAgents", e)),
            }
        }
        Ok(path.join(format!("{LABEL}.plist")))
    }
}

fn owned(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no input or memory preconditions.
    meta.uid() == unsafe { libc::geteuid() }
}

fn unmanaged() -> PlatformError {
    PlatformError::PermissionDenied(
        tr(
            "Файл или каталог автозапуска macOS не принадлежит пользователю либо был изменён вручную",
            "The macOS login item file or folder is not owned by this user or was modified manually",
        )
        .into(),
    )
}

fn xml_path(path: &Path) -> Result<String, PlatformError> {
    let text = path
        .to_str()
        .filter(|s| {
            path.is_absolute()
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
        })
        .ok_or_else(|| {
            PlatformError::Malformed(
                tr("Недопустимый путь LaunchAgent", "Invalid LaunchAgent path").into(),
            )
        })?;
    // These are element contents, never shell commands or XML attributes.
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}

fn plist(ui: &Path, config: Option<&Path>) -> Result<String, PlatformError> {
    let ui = xml_path(ui)?;
    let extra = match config {
        Some(path) => format!(
            "\n    <string>--config</string>\n    <string>{}</string>",
            xml_path(path)?
        ),
        None => String::new(),
    };
    let body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Managed by kbd53 -->
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{ui}</string>
    <string>--autostart</string>{extra}
  </array>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#
    );
    if body.len() as u64 > MAX_PLIST {
        return Err(PlatformError::Malformed(
            tr(
                "Путь LaunchAgent слишком длинный",
                "LaunchAgent path is too long",
            )
            .into(),
        ));
    }
    Ok(body)
}

// Recover only the two paths that may change when moving an installation
// or selecting a config. Every byte must match our generated format.
fn managed(body: &str) -> bool {
    let mut paths = body.lines().filter_map(|line| {
        let text = line
            .trim()
            .strip_prefix("<string>")?
            .strip_suffix("</string>")?;
        text.starts_with('/').then(|| {
            PathBuf::from(
                text.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&"),
            )
        })
    });
    let Some(ui) = paths.next() else { return false };
    ui.ends_with(UI) && plist(&ui, paths.next().as_deref()).is_ok_and(|expected| expected == body)
}

fn existing(path: &Path) -> io::Result<Option<String>> {
    let file = match fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || !owned(&meta) || meta.len() > MAX_PLIST {
        return Err(io::Error::other(unmanaged()));
    }
    let mut body = String::new();
    file.take(MAX_PLIST + 1).read_to_string(&mut body)?;
    if body.len() as u64 > MAX_PLIST || !managed(&body) {
        return Err(io::Error::other(unmanaged()));
    }
    Ok(Some(body))
}

impl AutoLaunch for LoginItem {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        existing(&self.path()?)
            .map(|body| body.is_some())
            .map_err(|e| PlatformError::io("inspect LaunchAgent", e))
    }

    fn enable(&self) -> Result<(), PlatformError> {
        if self
            .ui
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
        {
            return Err(PlatformError::Unavailable(
                tr(
                    "Перенесите kbd53.app в «Программы» и откройте оттуда перед включением автозапуска.",
                    "Move kbd53.app to Applications and open it from there before enabling launch at login.",
                )
                .into(),
            ));
        }
        let body = plist(&self.ui, self.config.as_deref())?;
        if !fs::metadata(&self.ui).is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0) {
            let ui = self.ui.display();
            return Err(PlatformError::Unavailable(tr_format!(
                "{ui} не найден или не исполняемый",
                "{ui} was not found or is not executable"
            )));
        }
        let path = self.path()?;
        let save = || -> io::Result<()> {
            let previous = existing(&path)?;
            if previous.as_deref() == Some(&body) {
                return Ok(());
            }
            let dir = path.parent().unwrap();
            fs::create_dir_all(dir)?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(body.as_bytes())?;
            if previous.is_some() && existing(&path)? == previous {
                file.persist(&path)?;
            } else {
                file.persist_noclobber(&path)?;
            }
            Ok(())
        };
        save().map_err(|e| PlatformError::io("write LaunchAgent", e))
    }

    fn disable(&self) -> Result<(), PlatformError> {
        let path = self.path()?;
        if existing(&path)
            .map_err(|e| PlatformError::io("inspect LaunchAgent", e))?
            .is_some()
        {
            fs::remove_file(path).map_err(|e| PlatformError::io("remove LaunchAgent", e))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn fixture(home: &Path) -> LoginItem {
        let ui = home.join("Mac & <test>").join(UI);
        fs::create_dir_all(ui.parent().unwrap()).unwrap();
        fs::write(&ui, "").unwrap();
        fs::set_permissions(&ui, fs::Permissions::from_mode(0o700)).unwrap();
        LoginItem {
            home: home.to_owned(),
            ui,
            config: None,
        }
    }

    #[test]
    fn a_temporary_app_translocation_path_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let item = fixture(&dir.path().join("AppTranslocation/UUID/d"));
        let err = item.enable().unwrap_err().to_string();
        assert!(err.contains("Программы"));
        assert!(!item.is_enabled().unwrap());
    }

    #[test]
    fn only_explicit_enable_creates_the_agent_and_arguments_are_separate() {
        let dir = tempfile::tempdir().unwrap();
        let item = fixture(dir.path());
        let path = dir
            .path()
            .join("Library/LaunchAgents/io.github.kbd53.ui.plist");
        assert!(!item.is_enabled().unwrap());
        item.disable().unwrap();
        assert!(!dir.path().join("Library").exists());
        item.enable().unwrap();
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("Mac &amp; &lt;test&gt;/kbd53-ui</string>"));
        assert!(body.contains("<string>--autostart</string>"));
        assert!(!body.contains("--config"));
        assert!(item.is_enabled().unwrap());

        let config = Path::new("Настройки &lt; $HOME.toml");
        let item = item.with_config(Some(config)).unwrap();
        assert_eq!(
            item.config.as_deref(),
            Some(std::path::absolute(config).unwrap().as_path())
        );
        item.enable().unwrap();
        item.enable().unwrap();
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.contains("<string>--config</string>\n    <string>/"));
        assert!(body.contains("Настройки &amp;lt; $HOME.toml</string>"));
        item.disable().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn custom_plists_and_links_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let item = fixture(dir.path());
        let path = item.path().unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let body = plist(&item.ui, None).unwrap();
        for foreign in [
            "another application".to_string(),
            body.replace("--autostart", "--custom"),
            body.replace(UI, "other"),
            body.replace("<true/>", "<false/>"),
        ] {
            fs::write(&path, &foreign).unwrap();
            assert!(item.enable().is_err());
            assert!(item.disable().is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
        }
        fs::remove_file(&path).unwrap();
        let other = dir.path().join("other.plist");
        fs::write(&other, &body).unwrap();
        symlink(&other, &path).unwrap();
        assert!(item.enable().is_err());
        assert!(item.disable().is_err());
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert!(item.enable().is_err());
        assert!(item.disable().is_err());
        assert_eq!(fs::read_to_string(&other).unwrap(), body);
    }

    #[test]
    fn invalid_paths_and_non_executable_ui_cannot_be_registered() {
        let dir = tempfile::tempdir().unwrap();
        let item = fixture(dir.path());
        fs::set_permissions(&item.ui, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(item.enable().is_err());
        assert!(item.with_config(Some(Path::new("a\nb"))).is_err());
        let other = tempfile::tempdir().unwrap();
        symlink(other.path(), dir.path().join("Library")).unwrap();
        assert!(fixture(dir.path()).enable().is_err());
        assert!(!other.path().join("LaunchAgents").exists());
    }
}
