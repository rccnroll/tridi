//! yazi's previews of our formats: a plugin (`yazi/main.lua`) that runs
//! `tridi thumb` into yazi's cache, and the rules in the user's yazi.toml
//! that send our extensions to it. yazi reads plugins and rules from the
//! user's config dir only, so a package can't install them: `tridi theme`
//! does, next to the Nautilus entry (`desktop.rs`).
//!
//! The rules go first in `[plugin] prepend_previewers`, ahead of the user's
//! own; ours are told apart by their `run`, which starts with `tridi`, and
//! replaced on every install, so a new extension (or an old rule that carried
//! a theme) needs no cleanup. Everything else in the file is kept as written.

// ========================================== Imports ========================================== {{{

use eyre::{OptionExt, WrapErr};
use std::{fs, io, path::Path};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use crate::desktop::write;

// }}}

// ========================================= Constants ========================================= {{{

/// The plugin, as written to `plugins/tridi.yazi/main.lua`.
const PLUGIN: &str = include_str!("../yazi/main.lua");

/// The plugin's name in a rule's `run`: yazi finds it as `tridi.yazi`.
const RUN: &str = "tridi";

// }}}

// ========================================== Install ========================================== {{{

/// Writes the plugin and our rules for `exts` into yazi's config `dir`;
/// files already up to date aren't touched.
pub fn install(dir: &Path, exts: &[&str]) -> eyre::Result<()> {
    let plugin = dir.join("plugins/tridi.yazi/main.lua");
    if fs::read_to_string(&plugin).ok().as_deref() != Some(PLUGIN) {
        write(&plugin, PLUGIN)?;
    }
    let toml = dir.join("yazi.toml");
    let old = match fs::read_to_string(&toml) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).wrap_err_with(|| format!("cannot read {}", toml.display())),
    };
    let new = with_rules(&old, exts).wrap_err_with(|| toml.display().to_string())?;
    if new != old {
        write(&toml, &new)?;
    }
    Ok(())
}

/// yazi.toml's text `old` with our rules first in `prepend_previewers`, one
/// per extension, and no other rule of ours.
fn with_rules(old: &str, exts: &[&str]) -> eyre::Result<String> {
    let mut doc: DocumentMut = old.parse().wrap_err("not valid TOML")?;
    let plugin = doc
        .entry("plugin")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_eyre("plugin isn't a table")?;
    let rules = plugin
        .entry("prepend_previewers")
        .or_insert(Item::Value(Value::Array(Array::new())))
        .as_array_mut()
        .ok_or_eyre("plugin.prepend_previewers isn't an array")?;
    rules.retain(|r| !is_ours(r));
    for (i, ext) in exts.iter().enumerate() {
        let mut rule = InlineTable::new();
        rule.insert("url", format!("*.{ext}").into());
        rule.insert("run", RUN.into());
        // one rule a line, as yazi's docs write them
        rules.insert_formatted(i, Value::InlineTable(rule).decorated("\n\t", ""));
    }
    rules.set_trailing_comma(true);
    rules.set_trailing("\n");
    Ok(doc.to_string())
}

/// Whether a rule runs our plugin, with or without arguments.
fn is_ours(rule: &Value) -> bool {
    let run = rule.as_inline_table().and_then(|t| t.get("run")).and_then(Value::as_str);
    run.is_some_and(|r| r.split_whitespace().next() == Some(RUN))
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, process};

    /// The `run` of each rule in `prepend_previewers`, with its url.
    fn rules(text: &str) -> Vec<(String, String)> {
        let doc: DocumentMut = text.parse().unwrap();
        let rules = doc["plugin"]["prepend_previewers"].as_array().unwrap();
        rules
            .iter()
            .map(|r| {
                let t = r.as_inline_table().unwrap();
                let get = |k| t.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
                (get("url"), get("run"))
            })
            .collect()
    }

    #[test]
    fn rules_come_first_and_keep_the_users() {
        let old = "# mine\n[mgr]\nshow_hidden = true\n\n[plugin]\nprepend_previewers = [\n\t{ url = \"*.raf\", run = \"raf\" },\n]\n";
        let new = with_rules(old, &["pcd", "step"]).unwrap();
        assert_eq!(
            rules(&new),
            [("*.pcd", "tridi"), ("*.step", "tridi"), ("*.raf", "raf")].map(|(u, r)| (u.to_owned(), r.to_owned()))
        );
        assert!(new.starts_with("# mine\n[mgr]\nshow_hidden = true\n"), "{new}");
    }

    // an extension gone: the old rules of ours go
    #[test]
    fn install_again_replaces_ours() {
        let once = with_rules("", &["pcd", "ply"]).unwrap();
        let twice = with_rules(&once, &["pcd"]).unwrap();
        assert_eq!(rules(&twice), [("*.pcd".to_owned(), "tridi".to_owned())]);
        assert_eq!(with_rules(&twice, &["pcd"]).unwrap(), twice, "nothing changes the second time");
    }

    // rules of an older tridi carried the theme: they become the plain ones
    #[test]
    fn rules_have_no_theme() {
        let old = "[plugin]\nprepend_previewers = [\n\t{ url = \"*.pcd\", run = \"tridi --theme=dark\" },\n]\n";
        let new = with_rules(old, &["pcd"]).unwrap();
        assert!(!new.contains("--theme"), "{new}");
        assert_eq!(rules(&new), [("*.pcd".to_owned(), "tridi".to_owned())]);
    }

    #[test]
    fn not_toml_is_an_error() {
        let err = |text| with_rules(text, &["pcd"]).unwrap_err().to_string();
        assert_eq!(err("[plugin"), "not valid TOML");
        assert_eq!(err("plugin = 3"), "plugin isn't a table");
    }

    #[test]
    fn install_writes_the_plugin_and_the_rules() {
        let dir = env::temp_dir().join(format!("tridi-yazi-{}", process::id()));
        install(&dir, &["pcd"]).unwrap();
        assert_eq!(fs::read_to_string(dir.join("plugins/tridi.yazi/main.lua")).unwrap(), PLUGIN);
        let toml = fs::read_to_string(dir.join("yazi.toml")).unwrap();
        assert_eq!(rules(&toml), [("*.pcd".to_owned(), "tridi".to_owned())]);
        fs::remove_dir_all(dir).unwrap();
    }
}

// }}}
