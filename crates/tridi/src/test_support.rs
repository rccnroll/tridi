//! Fixtures shared by the tests of several modules.

// ========================================== Imports ========================================== {{{

use std::{env, fs, path::PathBuf, process};

use crate::{
    Cloud,
    document::{Caps, Document, Overrides, State},
    file_id::FileId,
    math::AxisAlignedBoundingBox,
};

// }}}

// ========================================= Fixtures ========================================== {{{

pub fn tmp(name: &str, data: &[u8]) -> PathBuf {
    let dir = env::temp_dir().join(format!("tridi-test-{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, data).unwrap();
    p
}

/// A cloud of `points` alone, as a file without colors gives it.
pub fn cloud(points: Vec<[f32; 3]>) -> Cloud {
    let mut c = Cloud::default();
    c.points = points;
    c
}

pub fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt() < 1e-3
}

/// A cloud without colors: its auto is its tint among several files, the
/// height ramp alone.
pub fn tinted(fields: &[&str]) -> Caps {
    Caps {
        mesh: false,
        rgb: false,
        one_color: false,
        normals: false,
        fields: fields.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// A document of files shown with these caps, each in the scene.
pub fn shown(caps: Vec<Caps>) -> (Document, Vec<FileId>) {
    let mut doc = Document::new();
    let ids = (caps.into_iter().enumerate())
        .map(|(i, caps)| {
            let id = doc.add(format!("f{i}"), format!("f{i}"));
            let e = doc.get_mut(id).unwrap();
            e.in_scene = true;
            e.state = State::Shown {
                caps,
                count: 1,
                extent: AxisAlignedBoundingBox::EMPTY,
                loading: false,
                skipped: 0,
            };
            id
        })
        .collect();
    (doc, ids)
}

/// The i-th file's overrides.
pub fn own(doc: &Document, i: usize) -> &Overrides {
    &doc.entries()[i].overrides
}

// }}}
