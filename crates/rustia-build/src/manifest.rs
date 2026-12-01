use rustia_compiler::source_bundle::validate_module_key;
use std::{
    collections::BTreeSet,
    path::{Component, Path},
};
use toml_edit::{DocumentMut, Item, TableLike};

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Mode {
    Gameplay,
    Chunk,
    StrictChunk,
}

pub(super) struct Declaration {
    pub mode: Mode,
    pub name: String,
    pub root: String,
    pub entry: String,
    pub moddable: BTreeSet<String>,
}

pub(super) fn read(manifest: &str) -> Result<Vec<Declaration>, String> {
    let doc = manifest.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let config = doc
        .get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("rustia"))
        .and_then(Item::as_table_like)
        .ok_or("missing [package.metadata.rustia.bundles.NAME] declaration")?;
    check_keys(config, &["bundles"], "package.metadata.rustia")?;
    let bundles = config
        .get("bundles")
        .and_then(Item::as_table_like)
        .filter(|t| !t.is_empty())
        .ok_or("expected at least one [package.metadata.rustia.bundles.NAME] declaration")?;
    let mut declarations = Vec::new();
    let mut symbols = BTreeSet::new();
    for (name, config) in bundles.iter() {
        let symbol = name.to_ascii_uppercase();
        if !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(format!(
                "invalid bundle name {name:?}: expected an ASCII identifier starting with a letter"
            ));
        }
        if !symbols.insert(symbol) {
            return Err(format!("duplicate Rust identifier for bundle {name:?}"));
        }
        let table = config
            .as_table_like()
            .ok_or_else(|| format!("bundle {name:?} must be a table"))?;
        check_keys(table, &["root", "entry", "moddable", "mode"], name)?;
        let string = |key: &str| {
            table
                .get(key)
                .and_then(Item::as_str)
                .ok_or_else(|| format!("bundle {name:?} requires a string {key:?}"))
        };
        let root = string("root")?;
        if root.is_empty()
            || Path::new(root)
                .components()
                .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(format!(
                "bundle {name:?} root must be relative to the Cargo package"
            ));
        }
        let entry = string("entry")?;
        validate_module_key(entry).map_err(|e| format!("bundle {name:?} entry {entry:?}: {e}"))?;
        let mut moddable = BTreeSet::new();
        if let Some(paths) = table.get("moddable") {
            for path in paths
                .as_array()
                .ok_or_else(|| format!("bundle {name:?} moddable must be an array of paths"))?
            {
                let key = path
                    .as_str()
                    .ok_or("every moddable path must be a string")?;
                validate_module_key(key)
                    .map_err(|e| format!("invalid moddable path {key:?}: {e}"))?;
                if !moddable.insert(key.to_owned()) {
                    return Err(format!("duplicate moddable module {key:?}"));
                }
            }
        }
        let mode = match table.get("mode").map(Item::as_str) {
            None | Some(Some("gameplay")) => Mode::Gameplay,
            Some(Some("chunk")) => Mode::Chunk,
            Some(Some("strict-chunk")) => Mode::StrictChunk,
            _ => {
                return Err(format!(
                    "bundle {name:?} mode must be one of gameplay, chunk or strict-chunk"
                ))
            }
        };
        if mode != Mode::Gameplay && !moddable.is_empty() {
            return Err(format!(
                "bundle {name:?} moddable paths require gameplay mode"
            ));
        }
        declarations.push(Declaration {
            mode,
            name: name.into(),
            root: root.into(),
            entry: entry.into(),
            moddable,
        });
    }
    declarations.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(declarations)
}

fn check_keys(table: &dyn TableLike, keys: &[&str], context: &str) -> Result<(), String> {
    for (key, _) in table.iter() {
        if !keys.contains(&key) {
            return Err(format!(
                "unknown {context} key {key:?}; expected {}",
                keys.join(", ")
            ));
        }
    }
    Ok(())
}
