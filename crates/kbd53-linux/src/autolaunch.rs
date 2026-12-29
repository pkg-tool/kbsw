//! XDG application autostart, only changed by explicit request.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use kbd53_i18n::text;
use kbd53_platform::{AutoLaunch, PlatformError};

const HEADER: &str = "[Desktop Entry]\nType=Application\nName=kbd53\nExec=";
const FOOTER: &str = "\nX-GNOME-Autostart-enabled=true\n";

pub struct XdgAutoLaunch {
    path: PathBuf,
    config: Option<PathBuf>,
}

impl XdgAutoLaunch {
    pub fn new() -> Result<Self, PlatformError> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .ok_or_else(|| PlatformError::Unavailable(text::platform_autostart_home().into()))?;
        Ok(Self {
            path: config.join("autostart/kbd53.desktop"),
            config: None,
        })
    }

    pub fn with_config(mut self, config: Option<&Path>) -> Result<Self, PlatformError> {
        self.config = config
            .map(std::path::absolute)
            .transpose()
            .map_err(|e| PlatformError::io(text::platform_resolve_config(), e))?;
        Ok(self)
    }

    /// An explicit configure after moving a portable installation or installing
    /// the package must not leave the old daemon in an enabled login entry.
    pub fn refresh(&self) -> Result<bool, PlatformError> {
        self.refresh_for(&daemon_path()?)
    }

    fn refresh_for(&self, daemon: &Path) -> Result<bool, PlatformError> {
        match fs::symlink_metadata(&self.path) {
            Ok(meta) if !meta.is_file() => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(PlatformError::io(text::platform_inspect_autostart(), e)),
            _ => {}
        }
        let body = fs::read_to_string(&self.path)
            .map_err(|e| PlatformError::io(text::platform_read_autostart(), e))?;
        // Only migrate the exact default entry we generate. Keep custom
        // arguments, manually edited entries and disabled launchers intact.
        let Some(old) = body
            .strip_prefix(HEADER)
            .and_then(|line| line.strip_suffix(FOOTER))
            .and_then(|cmd| cmd.strip_suffix(" --autostart"))
        else {
            return Ok(false);
        };
        if !old.starts_with("\"/")
            || !old.ends_with("/kbd53d\"")
            || old[1..old.len() - 1].contains(['"', '\n', '\r'])
        {
            return Ok(false);
        }
        let new = quote(daemon)?;
        if old == new {
            return Ok(false);
        }
        self.write(&format!("{new} --autostart"))?;
        Ok(true)
    }

    fn write(&self, command: &str) -> Result<(), PlatformError> {
        let dir = self.path.parent().unwrap();
        let save = || -> io::Result<()> {
            fs::create_dir_all(dir)?;
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            write!(file, "{HEADER}{command}{FOOTER}")?;
            file.persist(&self.path)?;
            Ok(())
        };
        save().map_err(|e| PlatformError::io(text::platform_write_autostart(), e))
    }
}

fn daemon_path() -> Result<PathBuf, PlatformError> {
    let exe = std::env::current_exe()
        .map_err(|e| PlatformError::io(text::platform_resolve_executable(), e))?
        .with_file_name("kbd53d");
    if !exe.is_file() {
        return Err(PlatformError::Unavailable(text::autostart_missing(
            exe.display(),
        )));
    }
    Ok(exe)
}

fn quote(path: &Path) -> Result<String, PlatformError> {
    let value = path
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| PlatformError::Malformed(text::platform_autostart_path().into()))?;
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        match ch {
            '%' => quoted.push('%'),
            '\\' => quoted.push_str(r"\\\"),
            '"' | '$' | '`' => quoted.push_str(r"\\"),
            _ => {}
        }
        quoted.push(ch);
    }
    quoted.push('"');
    Ok(quoted)
}

impl AutoLaunch for XdgAutoLaunch {
    fn is_enabled(&self) -> Result<bool, PlatformError> {
        match fs::read_to_string(&self.path) {
            Ok(body) => Ok(!body
                .lines()
                .any(|line| matches!(line, "Hidden=true" | "X-GNOME-Autostart-enabled=false"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(PlatformError::io(text::platform_read_autostart(), e)),
        }
    }

    fn enable(&self) -> Result<(), PlatformError> {
        let mut command = format!("{} --autostart", quote(&daemon_path()?)?);
        if let Some(cfg) = &self.config {
            command.push_str(" --config ");
            command.push_str(&quote(cfg)?);
        }
        self.write(&command)
    }

    fn disable(&self) -> Result<(), PlatformError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(PlatformError::io(text::platform_remove_autostart(), e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_moves_only_a_default_enabled_entry() {
        let home = tempfile::tempdir().unwrap();
        let entry = XdgAutoLaunch {
            path: home.path().join("kbd53.desktop"),
            config: None,
        };
        let daemon = Path::new("/usr/bin/kbd53d");
        assert!(!entry.refresh_for(daemon).unwrap());
        assert!(!entry.path.exists());
        entry
            .write("\"/opt/old version/kbd53d\" --autostart")
            .unwrap();
        assert!(entry.refresh_for(daemon).unwrap());
        assert!(!entry.refresh_for(daemon).unwrap());
        assert_eq!(
            fs::read_to_string(&entry.path).unwrap(),
            format!("{HEADER}\"/usr/bin/kbd53d\" --autostart{FOOTER}")
        );
        for text in [
            format!("{HEADER}\"/opt/kbd53d\" --autostart --config \"/tmp/custom\"{FOOTER}"),
            format!("{HEADER}\"/opt/kbd53d\" --autostart{FOOTER}Hidden=true\n"),
            format!("{HEADER}\"/opt/other\" --autostart{FOOTER}"),
        ] {
            fs::write(&entry.path, &text).unwrap();
            assert!(!entry.refresh_for(daemon).unwrap());
            assert_eq!(fs::read_to_string(&entry.path).unwrap(), text);
        }
        entry.disable().unwrap();
        let other = home.path().join("other.desktop");
        fs::write(
            &other,
            format!("{HEADER}\"/opt/kbd53d\" --autostart{FOOTER}"),
        )
        .unwrap();
        std::os::unix::fs::symlink(&other, &entry.path).unwrap();
        assert!(!entry.refresh_for(daemon).unwrap());
        assert!(entry.path.is_symlink());
    }
}
