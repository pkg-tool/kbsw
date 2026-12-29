//! Edit only the settings requested by the caller, preserving the rest of the document.

use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::path::Path;

use kbd53_i18n::{io_error, text};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

use crate::{
    default_path, parse, parse_error, AppsConfig, Config, Hotkey, LayoutsConfig, Rule, RulesConfig,
};

pub fn set_auto(explicit: Option<&Path>, enabled: bool) -> Result<(), String> {
    set_general(explicit, "auto", Some(enabled.into()))
}

pub fn set_short_words(explicit: Option<&Path>, enabled: bool) -> Result<(), String> {
    set_general(explicit, "short_words", enabled.then(|| true.into()))
}

pub fn set_language(explicit: Option<&Path>, language: kbd53_i18n::Language) -> Result<(), String> {
    set_general(
        explicit,
        "language",
        (!language.is_system()).then(|| language.code().into()),
    )
}

pub fn set_cycle_word(explicit: Option<&Path>, enabled: bool) -> Result<(), String> {
    set_general(explicit, "cycle_word", enabled.then(|| true.into()))
}

pub fn set_hotkey(explicit: Option<&Path>, hotkey: Hotkey) -> Result<(), String> {
    set_general(explicit, "hotkey", Some(hotkey.name().into()))
}

pub fn set_case_hotkey(explicit: Option<&Path>, key: Hotkey) -> Result<(), String> {
    set_general(
        explicit,
        "case_hotkey",
        (key != Hotkey::Off).then(|| key.name().into()),
    )
}

fn set_general(explicit: Option<&Path>, key: &str, value: Option<Value>) -> Result<(), String> {
    update(explicit, |doc, _| {
        if value.is_none() && !doc.contains_key("general") {
            return Ok(());
        }
        set(section(doc, "general")?, key, value);
        Ok(())
    })
}

/// Check both lists together so moving an app cannot undo an external exclusion.
pub fn set_apps(
    explicit: Option<&Path>,
    expected: &AppsConfig,
    value: &AppsConfig,
) -> Result<(), String> {
    value.validate()?;
    update(explicit, |doc, cfg| {
        if &cfg.apps != expected {
            return Err(text::config_changed().into());
        }
        for (key, old, new) in [
            ("blocklist", &expected.blocklist, &value.blocklist),
            ("manual_only", &expected.manual_only, &value.manual_only),
        ] {
            if old != new {
                set(
                    section(doc, "apps")?,
                    key,
                    (!new.is_empty()).then(|| strings(new).into()),
                );
            }
        }
        if expected.remember_layout != value.remember_layout {
            set(
                section(doc, "apps")?,
                "remember_layout",
                value.remember_layout.then(|| true.into()),
            );
        }
        Ok(())
    })
}

/// Save layout preferences only if the caller's snapshot is still current.
pub fn set_layouts(
    explicit: Option<&Path>,
    expected: &LayoutsConfig,
    value: &LayoutsConfig,
) -> Result<(), String> {
    value.validate()?;
    update(explicit, |doc, cfg| {
        if &cfg.layouts != expected {
            return Err(text::config_changed().into());
        }
        if expected != value {
            let layouts = section(doc, "layouts")?;
            if expected.pairs != value.pairs {
                let pairs: Array = value.pairs.iter().map(|p| strings(p)).collect();
                set(layouts, "pairs", (!pairs.is_empty()).then(|| pairs.into()));
            }
            if expected.manual != value.manual {
                set(
                    layouts,
                    "manual",
                    (!value.manual.is_empty()).then(|| strings(&value.manual).into()),
                );
            }
        }
        Ok(())
    })
}

/// The snapshot includes the dictionary list, so an editor never reverts a
/// concurrent change to another preference within the rules section.
pub fn set_rules(
    explicit: Option<&Path>,
    expected: &RulesConfig,
    value: &RulesConfig,
) -> Result<(), String> {
    value.validate()?;
    update(explicit, |doc, cfg| {
        if &cfg.rules != expected {
            return Err(text::config_changed().into());
        }
        if expected != value {
            let rules = section(doc, "rules")?;
            if expected.dictionaries != value.dictionaries {
                let custom = value.dictionaries != RulesConfig::default().dictionaries;
                set(
                    rules,
                    "dictionaries",
                    custom.then(|| strings(&value.dictionaries).into()),
                );
            }
            if expected.suggest_exceptions != value.suggest_exceptions {
                set(
                    rules,
                    "suggest_exceptions",
                    value.suggest_exceptions.then(|| true.into()),
                );
            }
            if expected.entries != value.entries {
                set_entries(rules, &expected.entries, &value.entries)?;
            }
        }
        Ok(())
    })
}

fn strings(values: &[String]) -> Array {
    values.iter().map(String::as_str).collect()
}

fn section<'a>(doc: &'a mut DocumentMut, key: &str) -> Result<&'a mut dyn TableLike, String> {
    doc.entry(key)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| text::config_table(key))
}

fn set(table: &mut dyn TableLike, key: &str, value: Option<Value>) {
    let Some(value) = value else {
        table.remove(key);
        return;
    };
    if let Some(old) = table.get_mut(key).and_then(Item::as_value_mut) {
        replace_value(old, value);
    } else {
        table.insert(key, Item::Value(value));
    }
}

// Keep inline comments on pairs and names in multiline arrays.
fn replace_value(old: &mut Value, value: Value) {
    match (old, value) {
        (Value::Array(items), Value::Array(values)) => {
            while items.len() > values.len() {
                items.remove(items.len() - 1);
            }
            for (index, value) in values.into_iter().enumerate() {
                if let Some(item) = items.get_mut(index) {
                    replace_value(item, value);
                } else {
                    items.push(value);
                }
            }
        }
        (old, mut value) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
    }
}

fn set_entries(rules: &mut dyn TableLike, old: &[Rule], entries: &[Rule]) -> Result<(), String> {
    if entries.is_empty() {
        rules.remove("entries");
        return Ok(());
    }
    // Preserve both [[rules.entries]] and entries = [{ ... }] syntax.
    if !rules.contains_key("entries") {
        rules.insert("entries", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let list = rules
        .get_mut("entries")
        .ok_or_else(text::config_missing_entries)?;
    if let Some(tables) = list.as_array_of_tables_mut() {
        // toml_edit uses document positions to order tables when rendering.
        let positions: Vec<_> = tables.iter().filter_map(Table::position).collect();
        let rows = edited_rows(old, entries, std::mem::take(tables));
        for (index, mut row) in rows.enumerate() {
            if let Some(&position) = positions.get(index) {
                row.set_position(position);
            }
            tables.push(row);
        }
    } else if let Some(array) = list.as_array_mut() {
        let existing = array
            .iter_mut()
            .filter_map(Value::as_inline_table_mut)
            .map(std::mem::take);
        let rows = edited_rows(old, entries, existing);
        array.clear();
        for row in rows {
            array.push_formatted(Value::InlineTable(row));
        }
    } else {
        return Err(text::config_invalid_entries().into());
    }
    Ok(())
}

// Keep each rule's formatting and comments attached to it across removals and moves.
fn edited_rows<'a, T: TableLike + Default + 'a>(
    old: &'a [Rule],
    entries: &'a [Rule],
    existing: impl IntoIterator<Item = T>,
) -> impl Iterator<Item = T> + 'a {
    let mut by_key: HashMap<_, _> = old
        .iter()
        .zip(existing)
        .map(|(rule, row)| (rule.key(), (Some(rule), row)))
        .collect();
    entries.iter().map(move |rule| {
        let (previous, mut row) = by_key.remove(&rule.key()).unwrap_or_default();
        if previous.is_none_or(|r| r.pattern != rule.pattern) {
            set(&mut row, "pattern", Some(rule.pattern.as_str().into()));
        }
        if previous.is_none() && rule.prefix {
            set(&mut row, "prefix", Some(true.into()));
        }
        if previous.is_none_or(|r| r.target != rule.target) {
            set(&mut row, "target", rule.target.as_deref().map(Value::from));
        }
        if previous.is_none_or(|r| r.enabled != rule.enabled) {
            set(&mut row, "enabled", (!rule.enabled).then(|| false.into()));
        }
        row
    })
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(text::config_read_before_save(crate::read_error(&e))),
    }
}

fn update(
    explicit: Option<&Path>,
    edit: impl FnOnce(&mut DocumentMut, &Config) -> Result<(), String>,
) -> Result<(), String> {
    let path = explicit
        .map(Path::to_owned)
        .or_else(default_path)
        .ok_or_else(text::config_path_missing)?;
    let path = if path.is_symlink() {
        path.canonicalize()
            .map_err(|e| text::config_read_before_save(io_error(&e)))?
    } else {
        path
    };
    let source = read(&path)?;
    let text = source.as_deref().unwrap_or_default();
    let cfg = parse(&path, text).map_err(|e| e.to_string())?;
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|e| parse_error(&path, text, e.span()).to_string())?;
    edit(&mut doc, &cfg)?;
    let content = doc.to_string();
    if content == text {
        return Ok(());
    }
    parse(&path, &content).map_err(|e| e.to_string())?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| text::config_save(io_error(&e)))?;
    let mut file =
        tempfile::NamedTempFile::new_in(dir).map_err(|e| text::config_save(io_error(&e)))?;
    file.write_all(content.as_bytes())
        .map_err(|e| text::config_save(io_error(&e)))?;
    if read(&path)? != source {
        return Err(text::config_changed().into());
    }
    if source.is_some() {
        file.persist(&path)
    } else {
        file.persist_noclobber(&path)
    }
    .map_err(|e| text::config_save(io_error(&e.error)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_during_edit_aborts_the_write_and_discards_the_tempfile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let external = "# edited externally\n";
        std::fs::write(&path, "# original\n").unwrap();
        let result = update(Some(&path), |doc, _| {
            set(section(doc, "general")?, "auto", Some(false.into()));
            std::fs::write(&path, external).unwrap();
            Ok(())
        });
        assert_eq!(result.unwrap_err(), text::config_changed());
        assert_eq!(std::fs::read_to_string(path).unwrap(), external);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
