//! GNOME prefers a per-user UUID over its system counterpart. Only migrate
//! files installed by kbd53, never arbitrary content at a matching path.

use kbd53_i18n::{tr, tr_format};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use super::{Result, UUID};

const SCRIPT: &[u8] = include_bytes!("../../../../packaging/gnome/kbd53@kbd53.local/extension.js");
const METADATA: &[u8] =
    include_bytes!("../../../../packaging/gnome/kbd53@kbd53.local/metadata.json");
const FILES: [&str; 3] = ["extension.js", "metadata.json", "bin-dir"];
const MANIFEST: &str = ".kbd53-installed.sha256";

// The previous installer wrote exactly these two files and an absolute bin-dir.
// Older copies had no manifest. Never use an arbitrary filename as proof.
const LEGACY: &[u8] =
    b"1471004e0ad478755807fc11f846b3dfcee50bd13b3dce89c6a513b1897468c1  extension.js\n\
12f9c4d4aec527b1c9ac47a684913623bd3de84f53179a1f1fb40da22caffd26  metadata.json\n";

pub(super) fn user_path() -> Result<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or(tr(
            "Не удалось определить путь к каталогу расширений GNOME.",
            "Could not find the GNOME extensions directory.",
        ))?;
    Ok(data.join("gnome-shell/extensions").join(UUID))
}

fn checksums(dir: &Path) -> Result<Vec<u8>> {
    // All file names are constants. Never pass the contents of an existing
    // manifest to sha256sum or follow paths named in it.
    let output = Command::new("/usr/bin/sha256sum")
        .args(FILES)
        .current_dir(dir)
        .output()
        .map_err(|e| {
            tr_format!(
                "Не удалось запустить sha256sum из coreutils — {e}",
                "Could not run sha256sum from coreutils. {e}"
            )
        })?;
    if !output.status.success() {
        return Err(tr_format!(
            "Не удалось проверить файлы в {}",
            "Could not verify files in {}",
            dir.display()
        )
        .into());
    }
    Ok(output.stdout)
}

fn valid_path(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| c == Component::ParentDir)
}

fn current(dir: &Path) -> Result<bool> {
    Ok(fs::read(dir.join(FILES[0]))? == SCRIPT && fs::read(dir.join(FILES[1]))? == METADATA)
}

/// A missing directory is fine. Any ambiguous, linked or altered installation
/// is an error for both updating and removing a local copy.
fn owned(dir: &Path) -> Result<bool> {
    let refuse = || {
        tr_format!("Не могу подтвердить принадлежность {} программе kbd53. \
             Сохраните каталог вне gnome-shell/extensions и повторите команду. \
             Файлы оставлены без изменений.", "Cannot verify that kbd53 owns {}. Move this folder outside gnome-shell/extensions and try again. No files were changed.",
            dir.display()
        )
    };
    if !valid_path(dir) || dir.starts_with("/usr/share/gnome-shell/extensions") {
        return Err(refuse().into());
    }
    let mut exists = false;
    for parent in dir.ancestors() {
        match fs::symlink_metadata(parent) {
            Ok(meta) if !meta.is_dir() => return Err(refuse().into()),
            Ok(_) => exists |= parent == dir,
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    if !exists {
        return Ok(false);
    }
    let uid = fs::metadata("/proc/self")?.uid();
    if fs::metadata(dir)?.uid() != uid {
        return Err(refuse().into());
    }
    let mut count = 0;
    let mut manifest = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let meta = fs::symlink_metadata(entry.path())?;
        if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 {
            return Err(refuse().into());
        }
        if name == MANIFEST {
            manifest = true;
        } else if !FILES.iter().any(|file| name == *file) {
            return Err(refuse().into());
        }
        count += 1;
    }
    if count != FILES.len() + usize::from(manifest) {
        return Err(refuse().into());
    }
    let bin = fs::read_to_string(dir.join("bin-dir"))?;
    if !valid_path(Path::new(&bin)) || bin.chars().any(char::is_control) {
        return Err(refuse().into());
    }
    let signature = checksums(dir)?;
    let verified = if manifest {
        fs::read(dir.join(MANIFEST))? == signature
    } else {
        signature.starts_with(LEGACY) || current(dir)?
    };
    if !verified {
        return Err(refuse().into());
    }
    Ok(true)
}

pub(super) fn remove(dir: &Path) -> Result<bool> {
    if !owned(dir)? {
        return Ok(false);
    }
    for file in FILES {
        fs::remove_file(dir.join(file))?;
    }
    let manifest = dir.join(MANIFEST);
    if manifest.try_exists()? {
        fs::remove_file(manifest)?;
    }
    fs::remove_dir(dir)?;
    Ok(true)
}

pub(super) fn install() -> Result<bool> {
    let executable = std::env::current_exe()?;
    let bin = executable.parent().ok_or(tr(
        "Не найден каталог программы",
        "Could not find the application directory.",
    ))?;
    let system = Path::new("/usr/share/gnome-shell/extensions").join(UUID);
    prepare(&user_path()?, &system, bin)
}

fn prepare(user: &Path, system: &Path, bin: &Path) -> Result<bool> {
    if bin == Path::new("/usr/bin") {
        if !matches!(current(system), Ok(true)) {
            return Err(tr_format!("Системное расширение в {} отсутствует или отличается от поставки kbd53. Переустановите пакет.", "The system extension at {} is missing or differs from the one shipped with kbd53. Reinstall the package.",
                system.display()
            ).into());
        }
        // Future apt upgrades will only update the system copy.
        if remove(user)? {
            println!(
                "{}",
                tr_format!(
                    "Пользовательская копия заменена системным расширением из {}",
                    "Replaced the user copy with the system extension from {}",
                    system.display()
                )
            );
            return Ok(true);
        }
        return Ok(false);
    }
    let bin = bin
        .to_str()
        .filter(|s| valid_path(bin) && !s.chars().any(char::is_control) && *s == s.trim())
        .ok_or(tr(
            "Для запуска kbd53 нужен абсолютный путь в UTF-8 без управляющих символов.",
            "kbd53 needs an absolute UTF-8 path without control characters.",
        ))?;
    if owned(user)? && current(user)? && fs::read_to_string(user.join("bin-dir"))? == bin {
        return Ok(false);
    }

    // Prepare a complete copy before touching the previous installation.
    let parent = user.parent().ok_or(tr(
        "Не найден каталог расширений GNOME.",
        "Could not find the GNOME extensions directory.",
    ))?;
    fs::create_dir_all(parent)?;
    let stage = parent.join(format!(".kbd53-{}.tmp", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    let result = (|| {
        for (file, bytes) in FILES.into_iter().zip([SCRIPT, METADATA, bin.as_bytes()]) {
            fs::write(stage.join(file), bytes)?;
        }
        fs::write(stage.join(MANIFEST), checksums(&stage)?)?;
        remove(user)?;
        fs::rename(&stage, user)?;
        Ok(true)
    })();
    if result.is_err() {
        for file in FILES.into_iter().chain([MANIFEST]) {
            let _ = fs::remove_file(stage.join(file));
        }
        let _ = fs::remove_dir(stage);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::{tempdir, TempDir};

    fn fixture() -> (TempDir, PathBuf, PathBuf) {
        let root = tempdir().unwrap();
        let user = root.path().join("share/gnome-shell/extensions").join(UUID);
        let system = root.path().join("system").join(UUID);
        fs::create_dir_all(&system).unwrap();
        fs::write(system.join("extension.js"), SCRIPT).unwrap();
        fs::write(system.join("metadata.json"), METADATA).unwrap();
        (root, user, system)
    }

    #[test]
    fn archive_install_can_move_and_disable_twice() -> Result<()> {
        let (_root, user, system) = fixture();
        let old = Path::new("/opt/kbd53/bin");
        let new = Path::new("/home/test/new kbd53/bin");
        assert!(prepare(&user, &system, old)?);
        assert!(owned(&user)?);
        assert!(!prepare(&user, &system, old)?);
        assert!(prepare(&user, &system, new)?);
        assert_eq!(
            fs::read_to_string(user.join("bin-dir"))?,
            new.to_str().unwrap()
        );
        assert!(remove(&user)?);
        assert!(!remove(&user)?);
        assert!(!user.exists() && current(&system)?);
        Ok(())
    }

    #[test]
    fn package_migrates_only_after_validating_the_system_copy() -> Result<()> {
        let (_root, user, system) = fixture();
        prepare(&user, &system, Path::new("/opt/kbd53/bin"))?;
        let package = Path::new("/usr/bin");
        fs::remove_file(system.join("metadata.json"))?;
        assert!(prepare(&user, &system, package).is_err());
        assert!(owned(&user)?);
        fs::write(system.join("metadata.json"), METADATA)?;
        assert!(prepare(&user, &system, package)?);
        assert!(!user.exists() && current(&system)?);
        assert!(!prepare(&user, &system, package)?);
        assert!(!user.exists());
        Ok(())
    }

    #[test]
    fn unmarked_legacy_copy_needs_the_expected_content_and_an_absolute_bin_dir() -> Result<()> {
        let (_root, user, system) = fixture();
        prepare(&user, &system, Path::new("/opt/kbd53/bin"))?;
        fs::remove_file(user.join(MANIFEST))?;
        for path in ["", "relative", "/opt/../etc", "/opt/bin\n"] {
            fs::write(user.join("bin-dir"), path)?;
            assert!(remove(&user).is_err());
        }
        fs::write(user.join("bin-dir"), "/opt/old/bin")?;
        fs::write(user.join("extension.js"), b"custom")?;
        assert!(remove(&user).is_err());
        fs::write(user.join("extension.js"), SCRIPT)?;
        assert!(prepare(&user, &system, Path::new("/usr/bin"))?);
        assert!(!user.exists());
        Ok(())
    }

    #[test]
    fn edits_and_extra_files_block_both_replacement_and_removal() -> Result<()> {
        for name in FILES.into_iter().chain([MANIFEST, "notes.txt"]) {
            let (_root, user, system) = fixture();
            prepare(&user, &system, Path::new("/opt/kbd53/bin"))?;
            fs::write(user.join(name), b"/custom/content")?;
            for bin in ["/usr/bin", "/opt/archive/bin"] {
                assert!(prepare(&user, &system, Path::new(bin)).is_err());
            }
            assert!(remove(&user).is_err());
            assert_eq!(fs::read(user.join(name))?, b"/custom/content");
            assert!(user.join("extension.js").exists());
        }
        Ok(())
    }

    #[test]
    fn unsafe_paths_and_linked_directories_are_never_followed() -> Result<()> {
        let (root, user, system) = fixture();
        let bin = Path::new("/opt/kbd53/bin");
        for bad in [
            Path::new("relative"),
            Path::new("/usr/share/gnome-shell/extensions/kbd53@kbd53.local"),
            &root.path().join("missing/../other"),
        ] {
            assert!(prepare(bad, &system, bin).is_err());
            assert!(remove(bad).is_err());
        }
        fs::create_dir_all(user.parent().unwrap())?;
        symlink(&system, &user)?;
        assert!(prepare(&user, &system, bin).is_err());
        assert!(remove(&user).is_err());
        let alias = root.path().join("alias");
        symlink(user.parent().unwrap(), &alias)?;
        assert!(prepare(&alias.join("new"), &system, bin).is_err());
        assert!(!user.parent().unwrap().join("new").exists());
        assert!(current(&system)?);
        Ok(())
    }

    #[test]
    fn linked_files_with_matching_bytes_are_not_owned() -> Result<()> {
        for hard in [true, false] {
            let (_root, user, system) = fixture();
            prepare(&user, &system, Path::new("/opt/kbd53/bin"))?;
            let script = user.join("extension.js");
            fs::remove_file(&script)?;
            if hard {
                fs::hard_link(system.join("extension.js"), &script)?;
            } else {
                symlink(system.join("extension.js"), &script)?;
            }
            assert!(remove(&user).is_err());
            assert!(prepare(&user, &system, Path::new("/opt/other/bin")).is_err());
            assert!(current(&system)?);
        }
        Ok(())
    }
}
