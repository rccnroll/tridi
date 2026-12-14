//! The files read on loader threads and sent to the event loop as they come,
//! made ready for the scene.

// ========================================== Imports ========================================== {{{

use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
};
use three_d::{AxisAlignedBoundingBox, CpuModel, InnerSpace, Matrix, SquareMatrix, Vec3};
use three_d_asset::Geometry;
use winit::event_loop::EventLoopProxy;

use super::merge::merged;
use crate::{
    Cloud, FileId, Item, LoadResult, Purpose, auto_mode,
    display::{Caps, ColorMode},
    load, own_colors,
    render::framing::mesh_bounds,
    split_normals, triangles,
};

// }}}

// ========================================= Constants ========================================= {{{

/// A file this big is millions of points (a 100 MiB binary PCD, about 6M),
/// its read peaking at a few hundred MB. Opening several such scans used to
/// read one per core at once, the peaks adding up.
const BIG_FILE: u64 = 100 << 20;

/// How many big files are read at once: two keep a second core busy while
/// the first file goes up to the GPU.
const BIG_AT_ONCE: usize = 2;

// }}}

// ========================================== Loading ========================================== {{{

/// What a window shows, in legend order.
pub(crate) enum Source {
    File(PathBuf),
    Cloud { name: String, cloud: Cloud },
}

impl Source {
    /// Its name in the legend, the title and the lines on stdout.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::File(p) => label(p),
            Self::Cloud { name, .. } => name.clone(),
        }
    }

    /// What a pick line names: the path as given, or the cloud's name.
    pub(crate) fn given(&self) -> String {
        match self {
            Self::File(p) => p.to_string_lossy().into_owned(),
            Self::Cloud { name, .. } => name.clone(),
        }
    }
}

pub(crate) enum State {
    Loading,
    Failed,
    /// what it can show, its base tint, how many
    /// points or triangles so far and their bbox; `loading` until the last
    /// of a STEP file's solids is in, then how many were given up on
    Shown {
        caps: Caps,
        tint: [f32; 3],
        count: usize,
        unit: &'static str,
        bb: AxisAlignedBoundingBox,
        loading: bool,
        skipped: usize,
    },
}

/// What only the GPU takes of a piece. A cloud's points and normals aren't
/// here: the document keeps them (picking, N's lines) and the upload
/// borrows them from it.
pub(crate) enum Upload {
    Mesh(CpuModel),
    Cloud {
        colors: Option<Vec<[u8; 3]>>,
        fields: Vec<Vec<f32>>,
    },
}

/// A file read on a loader thread, or one of a STEP file's solids, made
/// ready for the scene.
pub(crate) struct Ready {
    pub(crate) upload: Upload,
    /// what its file can show, the same for each of a STEP file's solids
    pub(crate) caps: Caps,
    pub(crate) count: usize,
    pub(crate) unit: &'static str,
    /// the tight box of its points or placed vertices: the extent stdout
    /// says, what a surface pick's file is found by
    pub(crate) bb: AxisAlignedBoundingBox,
    /// its box as the scene places it: what the view frames
    pub(crate) bounds: AxisAlignedBoundingBox,
    /// a cloud's points, kept for picking, with their records in the file
    /// (no colors: the GPU has them)
    pub(crate) cloud: Option<Cloud>,
    /// N's lines: a mesh's vertices, placed, and their normals; a cloud's
    /// normals, one per point of `cloud` (none if it has none)
    pub(crate) vertices: Vec<[f32; 3]>,
    pub(crate) normals: Vec<[f32; 3]>,
}

/// Which `show()` a loader thread works for: the event loop outlives a
/// window, and a slow STEP file may still send pieces after it closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Generation(u64);

impl Generation {
    /// A new one for each window, never seen before in this process.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What other threads send the event loop: the loaders' pieces, the desktop's scheme.
pub(crate) enum UserEvent {
    /// the file `id`, or one of its solids if it's STEP; boxed, as it's
    /// much bigger than `Done`
    Part {
        generation: Generation,
        id: FileId,
        ready: Box<Ready>,
    },
    /// the file `id` is all in: how many solids were given up on, or why
    /// nothing came
    Done {
        generation: Generation,
        id: FileId,
        result: LoadResult<usize>,
    },
    /// the portal's new `color-scheme`, for every window: one that follows
    /// the desktop switches to its theme
    Scheme(u32),
}

impl UserEvent {
    /// Whether it was sent for the window of generation `g`.
    pub(crate) fn is_for(&self, g: Generation) -> bool {
        match self {
            Self::Part { generation, .. } | Self::Done { generation, .. } => *generation == g,
            Self::Scheme(_) => true,
        }
    }
}

/// A file to read: its id, its base tint, its path.
type Job = (FileId, [f32; 3], PathBuf);

/// The files split among the threads that read them, each group with how
/// many threads it gets, none for an empty one: those over `BIG_FILE`
/// (`size` says) on `BIG_AT_ONCE`, the others on one per core.
fn pools(files: Vec<Job>, cores: usize, size: &dyn Fn(&Path) -> u64) -> Vec<(Vec<Job>, usize)> {
    let (big, small): (Vec<Job>, Vec<Job>) = files.into_iter().partition(|(.., p)| size(p) > BIG_FILE);
    [(big, BIG_AT_ONCE), (small, cores)]
        .into_iter()
        .filter(|(jobs, _)| !jobs.is_empty())
        .map(|(jobs, most)| {
            let n = most.min(jobs.len());
            (jobs, n)
        })
        .collect()
}

/// Hands the clouds to the event loop at once and reads the files on as many
/// threads as there are cores, the big ones `BIG_AT_ONCE` at a time, each
/// sent to the event loop as it's ready.
/// `jobs` are each file's id, its base tint (the caller's, so it doesn't
/// change with the order they finish in) and where it comes from. Once
/// `stop` is set (the window closed) each thread ends: before its next
/// file, or within a STEP file, whose helper is killed.
pub(crate) fn load_all(
    jobs: Vec<(FileId, [f32; 3], Source)>,
    generation: Generation,
    stop: &Arc<AtomicBool>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    let several = jobs.len() > 1;
    let mut files = vec![];
    for (id, tint, source) in jobs {
        match source {
            Source::File(p) => files.push((id, tint, p)),
            Source::Cloud { cloud, .. } => {
                let ready = Box::new(ready(Item::Cloud(cloud, vec![]), tint, several));
                // the event loop is gone: nobody to show it to
                if proxy.send_event(UserEvent::Part { generation, id, ready }).is_err() {
                    return;
                }
                let done = UserEvent::Done {
                    generation,
                    id,
                    result: Ok(0),
                };
                if proxy.send_event(done).is_err() {
                    return;
                }
            }
        }
    }
    let cores = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    // a file that can't be measured is read as a small one: it fails at once
    let size = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    for (files, workers) in pools(files, cores, &size) {
        read_on(&files.into(), workers, generation, several, stop, proxy);
    }
}

/// Reads `files` on `workers` threads, each taking the next file not taken,
/// and sends what it reads to the event loop.
fn read_on(
    files: &Arc<[Job]>,
    workers: usize,
    generation: Generation,
    several: bool,
    stop: &Arc<AtomicBool>,
    proxy: &EventLoopProxy<UserEvent>,
) {
    let next = Arc::new(AtomicUsize::new(0));
    for _ in 0..workers {
        let (files, next, stop, proxy) = (Arc::clone(files), Arc::clone(&next), Arc::clone(stop), proxy.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Some((id, tint, p)) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                    break;
                };
                let (id, tint) = (*id, *tint);
                let result = load(p, crate::MESH, Purpose::View, &|| stop.load(Ordering::Relaxed), &mut |item| {
                    // the window closed, the helper not killed yet: nobody to show it to
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    #[expect(clippy::let_underscore_must_use, reason = "a closed window is found out below")]
                    let _ = proxy.send_event(UserEvent::Part {
                        generation,
                        id,
                        ready: Box::new(ready(item, tint, several)),
                    });
                });
                // the window is gone (a STEP load says Cancelled): nobody to tell
                if stop.load(Ordering::Relaxed) {
                    debug!("{}: window closed, not shown", label(p));
                    break;
                }
                // the event loop is gone (the thread that ran it ended)
                if proxy.send_event(UserEvent::Done { generation, id, result }).is_err() {
                    break;
                }
            }
        });
    }
}

/// Makes what was read ready for the scene, with what its file can show;
/// `tint` is its file's base tint, `several` whether other files are open.
fn ready(item: Item, tint: [f32; 3], several: bool) -> Ready {
    match item {
        Item::Cloud(mut c, fields) => {
            let own = own_colors(&c, several.then_some(tint)).is_some();
            let (normals, fields) = split_normals(fields);
            // a cloud's box in the scene is its tight box
            let bb = bbox(c.points.iter().copied().map(Vec3::from));
            Ready {
                bb,
                bounds: bb,
                caps: Caps {
                    mesh: false,
                    rgb: c.colors.is_some(),
                    normals: normals.is_some(),
                    fields: fields.iter().map(|f| f.name.clone()).collect(),
                    auto: auto_mode(own, several),
                },
                count: c.points.len(),
                unit: "points",
                upload: Upload::Cloud {
                    colors: c.colors.take(),
                    fields: fields.into_iter().map(|f| f.values).collect(),
                },
                cloud: Some(c),
                vertices: vec![],
                normals: normals.unwrap_or_default(),
            }
        }
        Item::Mesh(m) => {
            // as few parts as draw it: one draw call each, every frame
            let m = merged(m);
            let (vertices, normals) = vertex_normals(&m);
            Ready {
                vertices,
                normals,
                bb: bbox(m.geometries.iter().flat_map(|g| {
                    match &g.geometry {
                        Geometry::Triangles(t) => t
                            .positions
                            .to_f32()
                            .into_iter()
                            .map(|v| (g.transformation * v.extend(1.0)).truncate())
                            .collect(),
                        Geometry::Points(_) => vec![],
                    }
                })),
                // its parts boxed apart, as the scene places them
                bounds: mesh_bounds(&m),
                // its own colors or material; its vertex normals shade it
                caps: Caps {
                    mesh: true,
                    rgb: true,
                    normals: true,
                    fields: vec![],
                    auto: ColorMode::Rgb,
                },
                cloud: None,
                count: triangles(&m),
                unit: "triangles",
                upload: Upload::Mesh(m),
            }
        }
    }
}

/// A mesh's vertices where it places them and their normals, the ones
/// shading uses (the loader fills in those a file lacks), one per vertex. A
/// piece without normals, or whose placement can't be inverted (it squashes
/// it flat), is left out.
fn vertex_normals(m: &CpuModel) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let (mut vertices, mut normals) = (vec![], vec![]);
    for g in &m.geometries {
        let Geometry::Triangles(t) = &g.geometry else { continue };
        // normals move by the inverse transpose, so a stretched mesh's stay
        // across its faces
        let (Some(n), Some(inv)) = (&t.normals, g.transformation.invert()) else {
            continue;
        };
        let to_normal = inv.transpose();
        let p = t.positions.to_f32();
        for (p, n) in p.into_iter().zip(n) {
            vertices.push((g.transformation * p.extend(1.0)).truncate().into());
            let n = (to_normal * n.extend(0.0)).truncate();
            normals.push(n.normalize().into());
        }
    }
    (vertices, normals)
}

fn bbox<I: Iterator<Item = Vec3>>(pts: I) -> AxisAlignedBoundingBox {
    let mut bb = AxisAlignedBoundingBox::EMPTY;
    // one point at a time: a cloud's points are not copied to get its box
    for p in pts {
        bb.expand(&[p]);
    }
    bb
}

// }}}

// =========================================== Label =========================================== {{{

/// A file's name in the legend, the title and the lines on stdout: the last
/// component, or the whole path if it has none; lossy if not UTF-8.
pub(crate) fn label(p: &Path) -> String {
    p.file_name()
        .map_or_else(|| p.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

// }}}

// =========================================== Tests =========================================== {{{

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LIGHT;
    use std::ptr;

    // a window's late pieces never reach the next one
    #[test]
    fn stale_events_are_dropped() {
        let ours = Generation::next();
        let old = Generation::next();
        assert_ne!(ours, old);
        assert!(
            UserEvent::Done {
                generation: ours,
                id: FileId(0),
                result: Ok(0)
            }
            .is_for(ours)
        );
        assert!(
            !UserEvent::Done {
                generation: old,
                id: FileId(0),
                result: Ok(0)
            }
            .is_for(ours)
        );
    }

    /// Two points with these colors and these fields, all 0 and 1.
    fn cloud(colors: Option<Vec<[u8; 3]>>, fields: &[&str]) -> Item {
        let n = fields.len();
        let pcd = format!(
            "VERSION 0.7\nFIELDS x y z {}\nSIZE 4 4 4{}\nTYPE F F F{}\nCOUNT 1 1 1{}\nWIDTH 2\nHEIGHT 1\nPOINTS 2\nDATA ascii\n0 0 0{}\n1 1 1{}\n",
            fields.join(" "),
            " 4".repeat(n),
            " F".repeat(n),
            " 1".repeat(n),
            " 0".repeat(n),
            " 1".repeat(n),
        );
        let (_, fields) = tridi_formats::parse_cloud_with_fields(pcd.as_bytes(), "pcd", tridi_formats::ReadOptions::ALL).unwrap();
        let points = vec![[0.0; 3], [1.0; 3]];
        let mut cloud = Cloud::default();
        (cloud.points, cloud.colors) = (points, colors);
        Item::Cloud(cloud, fields)
    }

    // a stretched mesh's normals stay across its faces: a slope 1 in x
    // stretched twice along x tilts less
    #[test]
    fn mesh_normals_where_it_is_placed() {
        use three_d::{Mat4, vec3};
        use three_d_asset::{Indices, Positions, Primitive, TriMesh};
        let n = vec3(-1.0, 0.0, 1.0).normalize();
        let mesh = TriMesh {
            positions: Positions::F32(vec![vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 1.0), vec3(0.0, 1.0, 0.0)]),
            normals: Some(vec![n; 3]),
            indices: Indices::None,
            ..Default::default()
        };
        let m = CpuModel {
            name: String::new(),
            geometries: vec![Primitive {
                name: String::new(),
                transformation: Mat4::from_translation(vec3(0.0, 0.0, 5.0)) * Mat4::from_nonuniform_scale(2.0, 1.0, 1.0),
                animations: vec![],
                geometry: Geometry::Triangles(mesh),
                material_index: None,
            }],
            materials: vec![],
        };
        let (vertices, normals) = vertex_normals(&m);
        assert_eq!(vertices, [[0.0, 0.0, 5.0], [2.0, 0.0, 6.0], [0.0, 1.0, 5.0]]);
        let want = vec3(-1.0, 0.0, 2.0).normalize();
        for got in normals {
            assert!((Vec3::from(got) - want).magnitude() < 1e-5, "{got:?}");
        }
    }

    // an OBJ whose every triangle has a material of its own (a CAD export
    // colored face by face) is drawn as one part, not one draw call a
    // material: the reviewer's 100k-material OBJ took seconds a frame
    #[test]
    fn a_model_of_many_materials_is_one_part() {
        use crate::test_support::tmp;
        use std::fmt::Write as _;
        let (mut obj, mut mtl) = ("mtllib many.mtl\nv 0 0 0\nv 1 0 0\nv 1 1 0\n".to_owned(), String::new());
        for k in 0..1000_u16 {
            writeln!(
                mtl,
                "newmtl m{k}\nNs 10\nKa 0 0 0\nKd {} 0.5 0.25\nKs 0 0 0\nd 1\nillum 2",
                f32::from(k) / 1000.0
            )
            .unwrap();
            writeln!(obj, "usemtl m{k}\nf 1 2 3").unwrap();
        }
        tmp("many.mtl", mtl.as_bytes());
        let path = tmp("many.obj", obj.as_bytes());
        let mut parts = vec![];
        load(&path, LIGHT.mesh, Purpose::View, &|| false, &mut |item| {
            if let Upload::Mesh(m) = ready(item, LIGHT.tint(0), false).upload {
                parts.push(m.geometries.len());
            }
        })
        .unwrap();
        assert_eq!(parts, [1]);
    }

    // the points picking uses are the reader's, not a copy of them
    #[test]
    fn a_cloud_is_kept_not_copied() {
        let item = cloud(None, &["nx", "ny", "nz"]);
        let at = match &item {
            Item::Cloud(c, _) => c.points.as_ptr(),
            Item::Mesh(_) => ptr::null(),
        };
        let r = ready(item, LIGHT.tint(0), false);
        assert_eq!(r.cloud.unwrap().points.as_ptr(), at);
    }

    // big files read two at a time, so their peaks don't add up; the
    // others on every core
    #[test]
    fn at_most_two_big_files_at_once() {
        let job = |i: u32, mb: u64| (FileId(i), [0.0; 3], PathBuf::from(format!("{mb}")));
        let files: Vec<Job> = [5, 500, 2000, 50, 300, 1].iter().zip(0..).map(|(&mb, i)| job(i, mb)).collect();
        let size = |p: &Path| p.to_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) << 20;
        let ids = |jobs: &[Job]| jobs.iter().map(|j| j.0.0).collect::<Vec<_>>();
        let got: Vec<_> = pools(files, 16, &size).into_iter().map(|(jobs, n)| (ids(&jobs), n)).collect();
        assert_eq!(got, [(vec![1, 2, 4], 2), (vec![0, 3, 5], 3)]);
        // one big file: one thread for it; no small ones: no pool for them
        let got: Vec<_> = pools(vec![job(0, 500)], 16, &size)
            .into_iter()
            .map(|(jobs, n)| (ids(&jobs), n))
            .collect();
        assert_eq!(got, [(vec![0], 1)]);
    }

    // what a file can show, and today's rule as its auto
    #[test]
    fn caps_of_a_cloud() {
        let tint = LIGHT.tint(3);
        let r = ready(cloud(None, &["nx", "intensity", "ny", "nz", "curvature"]), tint, false);
        let c = &r.caps;
        assert!(!c.mesh && !c.rgb && c.normals);
        // N's: a normal per point, kept beside the points picking uses
        assert_eq!((r.normals.len(), r.vertices.len()), (2, 0));
        assert_eq!(c.fields, ["intensity", "curvature"]);
        assert_eq!(c.auto, ColorMode::Height);
        // several files: a tint, unless its own colors say something
        assert_eq!(ready(cloud(None, &[]), tint, true).caps.auto, ColorMode::Tint);
        let grey = Some(vec![[128; 3]; 2]);
        let r = ready(cloud(grey.clone(), &[]), tint, true);
        assert!(r.caps.rgb);
        assert_eq!(r.caps.auto, ColorMode::Tint);
        assert_eq!(ready(cloud(grey, &[]), tint, false).caps.auto, ColorMode::Rgb);
        let two = Some(vec![[128; 3], [26; 3]]);
        assert_eq!(ready(cloud(two, &[]), tint, true).caps.auto, ColorMode::Rgb);
    }
}

// }}}
