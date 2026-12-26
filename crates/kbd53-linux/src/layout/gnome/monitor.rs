//! A settings change invalidates the keyboard maps until the daemon restarts.
//! Never subscribe to the MRU list as if it were the configured source order.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dbus::blocking::Connection;
use kbd53_platform::PlatformError;

use super::{
    gsettings_get, parse_sources, settings_items, unavailable, LayoutSettings, Shell, SCHEMA,
};

const SOURCES: &str = "/org/gnome/desktop/input-sources/sources";
const OPTIONS: &str = "/org/gnome/desktop/input-sources/xkb-options";
const DCONF: &str = "type='signal',sender='ca.desrt.dconf',interface='ca.desrt.dconf.Writer',member='Notify',arg0path='/org/gnome/desktop/input-sources/'";

pub(super) struct Monitor(Mutex<Option<Watch>>);

enum Watch {
    Shell(Arc<Shell>, LayoutSettings),
    Dconf(Connection),
    Keyfile(Keyfile),
}

impl Monitor {
    pub(super) fn start(
        shell: Option<&Arc<Shell>>,
    ) -> Result<(Self, LayoutSettings), PlatformError> {
        let keyfile = std::env::var("GSETTINGS_BACKEND").as_deref() == Ok("keyfile");
        let snapshot = shell.and_then(|s| s.layout_settings().ok().map(|settings| (s, settings)));
        let watch = if keyfile {
            let config = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
                })
                .ok_or_else(|| {
                    PlatformError::Unavailable("missing GNOME settings directory".into())
                })?;
            Watch::Keyfile(Keyfile::open(config.join("glib-2.0/settings/keyfile"))?)
        } else if let Some((shell, settings)) = snapshot {
            let watch = Watch::Shell(shell.clone(), settings.clone());
            return Ok((Self(Mutex::new(Some(watch))), settings));
        } else {
            // IBus and older versions of the extension have no way to
            // report this change. Subscribe before taking the snapshot.
            let bus = Connection::new_session().map_err(unavailable)?;
            bus.add_match_no_cb(DCONF).map_err(unavailable)?;
            Watch::Dconf(bus)
        };
        let settings = (
            parse_sources(&gsettings_get(SCHEMA, "sources")?)?,
            settings_items(&gsettings_get(SCHEMA, "xkb-options")?)
                .map(str::to_owned)
                .collect(),
        );
        if snapshot.is_some_and(|(_, current)| current != settings) {
            return Err(PlatformError::Unavailable(
                "GNOME Shell has not applied the input source settings".into(),
            ));
        }
        Ok((Self(Mutex::new(Some(watch))), settings))
    }

    pub(super) fn check(&self) -> Result<(), PlatformError> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let unchanged = match guard.as_mut() {
            Some(Watch::Shell(shell, signature)) => shell.layout_settings()? == *signature,
            Some(Watch::Dconf(bus)) => dconf_unchanged(bus),
            Some(Watch::Keyfile(file)) => file.unchanged()?,
            None => false,
        };
        if unchanged {
            return Ok(());
        }
        // The extension reports the full applied list and options. A
        // subsequent exact match is safe. A dconf signal or file change
        // alone cannot establish what the compositor has applied.
        if !matches!(guard.as_ref(), Some(Watch::Shell(..))) {
            *guard = None;
        }
        Err(PlatformError::LayoutsChanged(
            "GNOME input sources or XKB options changed, restart kbd53d".into(),
        ))
    }
}

fn dconf_unchanged(bus: &Connection) -> bool {
    let channel = bus.channel();
    if channel.read_write(Some(std::time::Duration::ZERO)).is_err() {
        return false;
    }
    while let Some(message) = channel.pop_message() {
        if message.member().as_deref() != Some("Notify") {
            continue;
        }
        let Ok((prefix, changes)) = message.read2::<&str, Vec<&str>>() else {
            return false;
        };
        if relevant_change(prefix, &changes) {
            return false;
        }
    }
    true
}

fn relevant_change(prefix: &str, changes: &[&str]) -> bool {
    // dconf reports a key, a batch of paths relative to a prefix, or
    // a whole subtree reset. Paths for resets end in a slash.
    let affects = |path: &str| {
        [SOURCES, OPTIONS]
            .iter()
            .any(|key| *key == path || (path.ends_with('/') && key.starts_with(path)))
    };
    if changes.is_empty() {
        return affects(prefix);
    }
    changes
        .iter()
        .any(|suffix| affects(&format!("{prefix}{suffix}")))
}

// The GSettings keyfile backend emits no dconf signal. Its own file
// monitor can also be unavailable, e.g. when inotify is exhausted.
struct Keyfile {
    path: PathBuf,
    stamp: (u64, i64, i64),
    values: Vec<String>,
}

impl Keyfile {
    fn open(path: PathBuf) -> Result<Self, PlatformError> {
        let file = fs::File::open(&path).map_err(settings_io)?;
        let stamp = Self::stamp(&file.metadata().map_err(settings_io)?);
        let mut inside = false;
        let mut values = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(settings_io)?;
            if line.starts_with('[') {
                if inside {
                    break;
                }
                inside = line == "[org/gnome/desktop/input-sources]";
            } else if inside && (line.starts_with("sources=") || line.starts_with("xkb-options=")) {
                values.push(line);
            }
        }
        Ok(Self {
            path,
            stamp,
            values,
        })
    }

    fn stamp(meta: &fs::Metadata) -> (u64, i64, i64) {
        (meta.ino(), meta.mtime(), meta.mtime_nsec())
    }

    fn unchanged(&mut self) -> Result<bool, PlatformError> {
        if self.stamp == Self::stamp(&fs::metadata(&self.path).map_err(settings_io)?) {
            return Ok(true);
        }
        let next = Self::open(self.path.clone())?;
        self.stamp = next.stamp;
        Ok(next.values == self.values)
    }
}

fn settings_io(error: std::io::Error) -> PlatformError {
    PlatformError::io("read GNOME input source settings", error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dconf_filters_single_keys_batches_and_subtree_resets() {
        let parent = "/org/gnome/desktop/input-sources/";
        for key in [SOURCES, OPTIONS] {
            assert!(relevant_change(key, &[""]));
        }
        assert!(relevant_change(parent, &["mru-sources", "sources"]));
        assert!(relevant_change(
            "/org/",
            &["gnome/desktop/input-sources/xkb-options"]
        ));
        assert!(relevant_change("/org/gnome/", &["desktop/"]));
        assert!(relevant_change(parent, &[]));
        assert!(!relevant_change(parent, &["mru-sources", "per-window"]));
        assert!(!relevant_change(
            "/org/gnome/desktop/input-sources/mru-sources",
            &[""]
        ));
        assert!(!relevant_change("/", &["unrelated/"]));
    }

    #[test]
    fn keyfile_keeps_mru_but_rejects_reordering_replacement_or_options_until_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keyfile");
        let write = |sources: &str, options: &str, mru: &str| {
            let contents = format!(
                "[unrelated]\nsources={mru}\n[org/gnome/desktop/input-sources]\nsources={sources}\nxkb-options={options}\nmru-sources={mru}\n[other]\nxkb-options={mru}\n"
            );
            let new = dir.path().join("updated");
            fs::write(&new, contents).unwrap();
            fs::rename(new, &path).unwrap();
        };
        let us = "[('xkb', 'us'), ('xkb', 'ru')]";
        let ru = "[('xkb', 'ru'), ('xkb', 'us')]";
        let variant = "[('xkb', 'us'), ('xkb', 'ru+mac')]";
        for (sources, options) in [(ru, "[]"), (variant, "[]"), (us, "['compose:ralt']")] {
            write(us, "[]", us);
            let watch = Monitor(Mutex::new(Some(Watch::Keyfile(
                Keyfile::open(path.clone()).unwrap(),
            ))));
            write(us, "[]", ru);
            watch.check().unwrap();
            watch.check().unwrap();
            write(sources, options, ru);
            assert!(watch.check().is_err());
            write(us, "[]", us);
            assert!(watch.check().is_err());
        }
    }
}
