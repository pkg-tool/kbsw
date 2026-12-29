//! Compile the catalogs to ordinary functions. The GUI can render a label
//! without allocating, taking a lock or opening a translation file.

use std::{collections::BTreeSet, env, fmt::Write, fs, path::PathBuf};
use toml::Table;

struct Catalog {
    code: String,
    variant: String,
    name: String,
    messages: Table,
}

fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

impl Catalog {
    fn read(path: PathBuf) -> Self {
        let code = path.file_stem().unwrap().to_str().unwrap().to_owned();
        assert!(
            !code.eq_ignore_ascii_case("auto")
                && code.split('-').all(|tag| {
                    !tag.is_empty() && tag.bytes().all(|c| c.is_ascii_alphanumeric())
                }),
            "Invalid language tag {code}"
        );
        let mut data = fs::read_to_string(path)
            .unwrap()
            .parse::<Table>()
            .unwrap_or_else(|e| panic!("Invalid {code} catalog. {e}"));
        let mut take = |key| {
            data.remove(key)
                .unwrap_or_else(|| panic!("Missing {key} in {code}"))
        };
        let variant = take("variant").as_str().unwrap().to_owned();
        let name = take("native_name").as_str().unwrap().to_owned();
        let toml::Value::Table(messages) = take("messages") else {
            panic!("Expected [messages] in {code}");
        };
        assert!(
            identifier(&variant)
                && variant != "System"
                && !name.trim().is_empty()
                && !name.contains(char::is_control)
                && data.is_empty(),
            "Invalid metadata in {code}"
        );
        Self {
            code,
            variant,
            name,
            messages,
        }
    }

    fn message(&self, key: &str) -> &str {
        self.messages
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
            .unwrap_or_else(|| panic!("Missing or invalid {} message {key}", self.code))
    }
}

// Use named fields throughout, even for messages shared with the Linux menus.
// The stable argument order is independent of the order used in any translation.
fn fields(key: &str, message: &str) -> BTreeSet<String> {
    let mut fields = BTreeSet::new();
    let mut rest = message;
    while let Some((before, after)) = rest.split_once('{') {
        assert!(!before.contains('}'), "Unmatched brace in {key}");
        let (field, tail) = after
            .split_once('}')
            .unwrap_or_else(|| panic!("Unclosed field in {key}"));
        assert!(identifier(field), "Invalid field {field} in {key}");
        fields.insert(field.to_owned());
        rest = tail;
    }
    assert!(!rest.contains('}'), "Unmatched brace in {key}");
    fields
}

fn main() {
    println!("cargo:rerun-if-changed=locales");
    let mut catalogs = fs::read_dir("locales")
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .map(Catalog::read)
        .collect::<Vec<_>>();
    catalogs.sort_by_key(|catalog| catalog.name.to_lowercase());
    let mut codes = BTreeSet::new();
    let mut variants = BTreeSet::new();
    let mut names = BTreeSet::new();
    let base = catalogs
        .iter()
        .find(|c| c.code == "en")
        .expect("Missing English catalog");
    let mut out = String::from("languages! {\n");
    for c in &catalogs {
        assert!(
            codes.insert(c.code.to_ascii_lowercase())
                && variants.insert(&c.variant)
                && names.insert(c.name.trim().to_lowercase()),
            "Duplicate language code, variant or native name in {}",
            c.code
        );
        for key in c.messages.keys() {
            assert!(
                base.messages.contains_key(key),
                "Unknown {} message {key}",
                c.code
            );
        }
        writeln!(out, "{} => ({:?}, {:?}),", c.variant, c.code, c.name).unwrap();
    }
    out.push_str("}\npub mod text {\nuse super::Language;\n");
    for key in base.messages.keys() {
        assert!(identifier(key), "Invalid message key {key}");
        let names = fields(key, base.message(key));
        let params = names
            .iter()
            .map(|name| format!("{name}: impl std::fmt::Display"))
            .collect::<Vec<_>>()
            .join(", ");
        let result = if names.is_empty() {
            "&'static str"
        } else {
            "String"
        };
        writeln!(
            out,
            "pub fn {key}({params}) -> {result} {{ match super::current() {{"
        )
        .unwrap();
        for c in &catalogs {
            let msg = c.message(key);
            assert_eq!(
                names,
                fields(key, msg),
                "Different placeholders in {} message {key}",
                c.code
            );
            if c.code == "en" {
                out.push_str("Language::System | ");
            }
            write!(out, "Language::{} => ", c.variant).unwrap();
            if names.is_empty() {
                writeln!(out, "{msg:?},").unwrap();
            } else {
                writeln!(out, "format!({msg:?}),").unwrap();
            }
        }
        out.push_str("}}\n");
    }
    out.push_str("}\n");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(output.join("catalog.rs"), out).unwrap();
}
