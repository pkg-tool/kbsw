//! Local word lists, bundled vocabulary and Hunspell morphology in Rust.

use std::collections::HashSet;
use std::fs;
use std::hash::RandomState;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kbd53_core::layout::Layout;
use kbd53_core::rules::{Dictionaries, Lexicon};
use tracing::{info, warn};

type Forms = spellbook::Dictionary<RandomState>;

/// Search user data first, then portable bundles and system packages.
#[must_use]
pub fn default_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")));
    if let Some(home) = data_home {
        dirs.push(home.join("kbd53/dicts"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            dirs.push(bin.join("dicts"));
            if let Some(prefix) = bin.parent() {
                #[cfg(target_os = "macos")]
                dirs.push(prefix.join("Resources/dicts"));
                dirs.push(prefix.join("share/kbd53/dicts"));
            }
        }
    }
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for base in std::env::split_paths(&system).filter(|p| p.is_absolute()) {
        dirs.push(base.join("kbd53/dicts"));
        dirs.push(base.join("hunspell"));
        dirs.push(base.join("myspell/dicts"));
    }
    dirs
}

struct Sources {
    builtin: Option<&'static str>,
    text: Option<PathBuf>,
    dic: Option<PathBuf>,
}

impl Sources {
    fn find(lang: &str, dirs: &[PathBuf]) -> Option<Self> {
        if lang.is_empty()
            || !lang
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        let builtin = match lang {
            "en" => Some(include_str!("../../../dicts/en.txt")),
            "ru" => Some(include_str!("../../../dicts/ru.txt")),
            "de" => Some(include_str!("../../../dicts/de.txt")),
            _ => None,
        };
        let text = dirs
            .iter()
            .map(|dir| dir.join(format!("{lang}.txt")))
            .find(|path| has_word(path));
        let locale = match lang {
            "en" => "en_US".to_owned(),
            "uk" => "uk_UA".to_owned(),
            _ => format!("{lang}_{}", lang.to_ascii_uppercase()),
        };
        let dic = dirs
            .iter()
            .flat_map(|dir| {
                [
                    dir.join(lang).join("index.dic"),
                    dir.join(format!("{lang}.dic")),
                    dir.join(format!("{locale}.dic")),
                ]
            })
            // Resolve a versioned bundle before opening either file. A concurrent
            // update may atomically replace the directory symlink.
            .filter_map(|path| path.canonicalize().ok())
            .find(|p| is_hunspell_pair(p));
        (builtin.is_some() || text.is_some() || dic.is_some()).then_some(Self {
            builtin,
            text,
            dic,
        })
    }

    fn summary(&self, builtin_label: &str) -> String {
        let mut parts = Vec::new();
        if self.builtin.is_some() {
            parts.push(builtin_label.to_owned());
        }
        if let Some(path) = &self.text {
            parts.push(path.display().to_string());
        }
        if let Some(path) = &self.dic {
            parts.push(format!("{} (Hunspell)", path.display()));
        }
        parts.join(" + ")
    }
}

// Ignore empty templates so they cannot mask a usable lower-priority list.
fn has_word(path: &Path) -> bool {
    path.is_file()
        && fs::File::open(path).is_ok_and(|file| {
            BufReader::new(file)
                .lines()
                .map_while(Result::ok)
                .any(|line| parse(&line).next().is_some())
        })
}

// Skip empty templates and incomplete or non-UTF-8 dictionary pairs.
fn is_hunspell_pair(dic: &Path) -> bool {
    if !dic.is_file() || !dic.with_extension("aff").is_file() {
        return false;
    }
    let Ok(dic_file) = fs::File::open(dic) else {
        return false;
    };
    let mut lines = BufReader::new(dic_file).lines();
    let count = lines.next().and_then(Result::ok).and_then(|line| {
        line.trim_start_matches('\u{feff}')
            .trim()
            .parse::<usize>()
            .ok()
    });
    if count.unwrap_or_default() == 0 || !matches!(lines.next(), Some(Ok(_))) {
        return false;
    }
    let Ok(aff) = fs::File::open(dic.with_extension("aff")) else {
        return false;
    };
    BufReader::new(aff)
        .lines()
        .take(128)
        .map_while(Result::ok)
        .any(|line| {
            let mut fields = line.trim_start_matches('\u{feff}').split_whitespace();
            fields.next() == Some("SET")
                && fields
                    .next()
                    .is_some_and(|encoding| encoding.eq_ignore_ascii_case("UTF-8"))
        })
}

/// Describe the same data sources used by the detector.
#[must_use]
pub fn source_summary(lang: &str, dirs: &[PathBuf]) -> Option<String> {
    Sources::find(lang, dirs).map(|sources| sources.summary(kbd53_i18n::text::dictionary_builtin()))
}

fn parse(text: &str) -> impl Iterator<Item = String> + '_ {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|word| {
            !word.starts_with('#')
                && word.chars().any(char::is_alphabetic)
                && !word.chars().any(|c| c.is_control() || c.is_whitespace())
        })
        .map(str::to_lowercase)
}

struct Dictionary {
    words: HashSet<String>,
    forms: Option<Forms>,
}

impl std::fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dictionary")
            .field("words", &self.words.len())
            .finish_non_exhaustive()
    }
}

impl Dictionary {
    fn load(sources: &Sources) -> Self {
        let mut words = parse(sources.builtin.unwrap_or_default()).collect::<HashSet<_>>();
        if let Some(path) = &sources.text {
            match fs::read_to_string(path) {
                Ok(text) => words.extend(parse(&text)),
                Err(error) => warn!(path = %path.display(), %error, "cannot read word list"),
            }
        }
        let forms = sources
            .dic
            .as_deref()
            .and_then(|path| load_forms(path, &mut words));
        Self { words, forms }
    }
}

fn load_forms(path: &Path, words: &mut HashSet<String>) -> Option<Forms> {
    let text = fs::read_to_string(path)
        .inspect_err(|e| {
            warn!(path = %path.display(), error = %e, "cannot read dictionary");
        })
        .ok()?;
    let result = fs::read_to_string(path.with_extension("aff"))
        .map_err(|e| e.to_string())
        .and_then(|aff| {
            Forms::new_with_hasher(&aff, &text, RandomState::new()).map_err(|e| e.to_string())
        });
    match result {
        Ok(forms) => Some(forms),
        Err(error) => {
            warn!(path = %path.display(), %error, "using stems without affixes");
            for line in text.lines().skip(1) {
                words.extend(parse(line.split('/').next().unwrap_or_default()));
            }
            None
        }
    }
}

impl Lexicon for Dictionary {
    fn contains(&self, word: &str) -> bool {
        if Lexicon::contains(&self.words, word) {
            return true;
        }
        let Some(forms) = &self.forms else {
            return false;
        };
        // Numbers and punctuation can be valid in a spelling checker. Here
        // they would change the span to erase at the caret.
        if word.len() > 255
            || !word
                .split(['\'', '’'])
                .all(|s| !s.is_empty() && s.chars().all(char::is_alphabetic))
        {
            return false;
        }
        if forms.check(word) {
            return true;
        }
        let mut chars = word.chars();
        match chars.next() {
            Some(first) if first.is_lowercase() => {
                let mut title = first.to_uppercase().collect::<String>();
                title.push_str(chars.as_str());
                forms.check(&title)
            }
            _ => forms.check(&word.to_lowercase()),
        }
    }
}

/// Load each selected language once and share it across its keyboard variants.
#[must_use]
pub fn build(requested: &[String], layouts: &[Layout], dirs: &[PathBuf]) -> Dictionaries {
    let mut out = Dictionaries::new();
    let mut loaded = HashSet::new();
    for lang in requested {
        if !loaded.insert(lang) {
            continue;
        }
        let mut matches = layouts
            .iter()
            .filter(|layout| layout.language == *lang)
            .peekable();
        if matches.peek().is_none() {
            continue;
        }
        let Some(sources) = Sources::find(lang, dirs) else {
            warn!(lang, "no dictionary available");
            continue;
        };
        let words = Arc::new(Dictionary::load(&sources));
        info!(lang, sources = %sources.summary("built-in"), "loaded dictionary");
        for layout in matches {
            out.insert_shared(layout.id, words.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kbd53_core::{LayoutId, LayoutMap};

    fn layout(id: u32, language: &str) -> Layout {
        Layout {
            id: LayoutId(id),
            code: language.to_owned(),
            language: language.to_owned(),
            display_name: language.to_owned(),
            map: LayoutMap::new(),
        }
    }

    #[test]
    fn parse_skips_comments_and_blanks() {
        let raw = "\u{feff}# hello\nfoo\nBAR\n\n  baz\n invalid word\n123\n";
        let s: HashSet<_> = parse(raw).collect();
        assert_eq!(s, HashSet::from(["foo".into(), "bar".into(), "baz".into()]));
    }

    #[test]
    fn builtins_are_available_after_relocation_across_all_variants() {
        let layouts = [layout(1, "ru"), layout(3, "ru"), layout(5, "en")];
        let dicts = build(&["ru".into()], &layouts, &[]);
        for key in [LayoutId(1), LayoutId(3)] {
            for word in ["Привет", "дела", "идёшь", "люблю"] {
                assert!(dicts.contains(key, word), "missing {word} in {key:?}");
            }
            assert!(!dicts.contains(key, "руддщ"));
        }
        assert!(!dicts.contains(LayoutId(5), "hello"));
        assert_eq!(source_summary("de", &[]).as_deref(), Some("built-in"));
        assert!(source_summary("../ru", &[]).is_none());
    }

    #[test]
    fn personal_words_merge_with_complete_hunspell_pairs() {
        let base = tempfile::tempdir().unwrap();
        let user = base.path().join("user");
        let system = base.path().join("system");
        fs::create_dir(&user).unwrap();
        fs::create_dir(&system).unwrap();
        fs::write(user.join("ru.txt"), "# custom\nАвтостикер\n").unwrap();
        fs::write(user.join("ru.dic"), "1\nразорванный\n").unwrap();
        fs::write(
            system.join("ru_RU.aff"),
            "SET UTF-8\nSFX A Y 1\nSFX A о а о\n",
        )
        .unwrap();
        fs::write(system.join("ru_RU.dic"), "1\nдерево/A\n").unwrap();

        let dirs = [user, system];
        let lexicon = build(&["ru".into()], &[layout(2, "ru")], &dirs);
        let id = LayoutId(2);
        assert!(lexicon.contains(id, "АВТОСТИКЕР"));
        assert!(lexicon.contains(id, "привет"));
        assert!(lexicon.contains(id, "дерево"));
        assert!(!lexicon.contains(id, "разорванный"));
        assert!(!lexicon.contains(id, "дерево."));
        assert!(!lexicon.contains(id, "123"));
        assert!(lexicon.contains(id, "дерева"));
    }

    #[test]
    fn a_missing_affix_file_keeps_stems_without_exposing_flags() {
        let base = tempfile::tempdir().unwrap();
        let path = base.path().join("test.dic");
        fs::write(&path, "2\nTree/S\nДерево/A\n").unwrap();
        let mut words = HashSet::new();
        assert!(load_forms(&path, &mut words).is_none());
        assert_eq!(words, HashSet::from(["tree".into(), "дерево".into()]));
    }

    #[test]
    fn empty_word_list_cannot_hide_a_usable_dictionary() {
        let empty = tempfile::tempdir().unwrap();
        let usable = tempfile::tempdir().unwrap();
        fs::write(empty.path().join("xx.txt"), "# a template\n\n").unwrap();
        fs::write(usable.path().join("xx.txt"), "hello\n").unwrap();
        let dirs = [empty.path().to_owned(), usable.path().to_owned()];
        assert!(source_summary("xx", &dirs[..1]).is_none());
        let lexicon = build(&["xx".into()], &[layout(0, "xx")], &dirs);
        assert!(lexicon.contains(LayoutId(0), "hello"));
    }
}
