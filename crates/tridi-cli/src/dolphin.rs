//! Dolphin's previews of our formats, turned on. Dolphin shows every
//! installed thumbnailer until the user saves its Previews settings once;
//! from then on `[PreviewSettings] Plugins=` in dolphinrc lists the ones on,
//! and a thumbnailer installed later stays off. `tridi theme` adds ours to
//! that list when there is one; without it they're on already.
//!
//! Ours are two names for one thing: `tridithumbnail`, the KDE 5 plugin
//! (`packaging/kde/`), and `tridi`, the `tridi.thumbnailer` entry KDE 6
//! reads, named after its file.

// ========================================== Imports ========================================== {{{

use eyre::WrapErr;
use std::{fs, io, path::Path};

use crate::desktop::write;

// }}}

// ========================================= Constants ========================================= {{{

/// Our plugin ids, as Dolphin's list names them.
const IDS: [&str; 2] = ["tridithumbnail", "tridi"];

const SECTION: &str = "[PreviewSettings]";

const KEY: &str = "Plugins=";

// }}}

// ========================================== Enable =========================================== {{{

/// Adds our ids to the saved list in `dolphinrc`, if it has one; a missing
/// file, section or key is left alone.
pub fn enable(dolphinrc: &Path) -> eyre::Result<()> {
    let old = match fs::read_to_string(dolphinrc) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).wrap_err_with(|| format!("cannot read {}", dolphinrc.display())),
    };
    match with_ids(&old) {
        Some(new) => write(dolphinrc, &new),
        None => Ok(()),
    }
}

/// dolphinrc's text with our ids at the end of the saved list; None if
/// there is no list, or ours are in it already.
fn with_ids(old: &str) -> Option<String> {
    let mut section = "";
    let mut changed = false;
    let mut lines: Vec<String> = Vec::new();
    for line in old.lines() {
        if line.starts_with('[') {
            section = line.trim();
        }
        match line.strip_prefix(KEY) {
            Some(list) if section == SECTION => {
                // KConfig separates a list with commas; an id has none
                let mut ids: Vec<&str> = list.split(',').filter(|s| !s.is_empty()).collect();
                for id in IDS {
                    if !ids.contains(&id) {
                        ids.push(id);
                        changed = true;
                    }
                }
                lines.push(format!("{KEY}{}", ids.join(",")));
            }
            _ => lines.push(line.to_owned()),
        }
    }
    changed.then(|| lines.join("\n") + if old.ends_with('\n') { "\n" } else { "" })
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_list_gets_ours() {
        let old = "[General]\nPlugins=other\n\n[PreviewSettings]\nPlugins=svgthumbnail,imagethumbnail\n";
        assert_eq!(
            with_ids(old).unwrap(),
            "[General]\nPlugins=other\n\n[PreviewSettings]\nPlugins=svgthumbnail,imagethumbnail,tridithumbnail,tridi\n"
        );
    }

    #[test]
    fn no_list_or_ours_already_changes_nothing() {
        assert_eq!(with_ids("[General]\nShowFullPath=true\n"), None, "never saved: all on");
        assert_eq!(with_ids("[PreviewSettings]\nPlugins=tridi,tridithumbnail\n"), None);
        // the user turned every preview off: ours go in, as the user asked for them by running `tridi theme`
        assert_eq!(
            with_ids("[PreviewSettings]\nPlugins=\n").as_deref(),
            Some("[PreviewSettings]\nPlugins=tridithumbnail,tridi\n")
        );
    }
}

// }}}
