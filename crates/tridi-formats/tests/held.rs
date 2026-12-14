//! What a read holds: the cloud it keeps, not the file. A counting
//! allocator measures the peak, in this test binary of its own, one test.

#![expect(clippy::unwrap_used, reason = "a test may panic: that is its failure")]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    env,
    fmt::Write as _,
    fs,
    io::Write,
    process,
    sync::atomic::{AtomicUsize, Ordering},
};

use tridi_formats::{ReadOptions, load_cloud_with_fields};

/// The system allocator, counting the bytes allocated now and at most.
struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = NOW.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every call goes to the system allocator as it came
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's layout, as GlobalAlloc requires
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: a block this allocator gave, with its layout
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: a block this allocator gave, with its layout
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            NOW.fetch_sub(layout.size(), Ordering::Relaxed);
            grew(new_size);
        }
        p
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The most `f` held at once, past what was held before it.
fn peak(f: impl FnOnce()) -> usize {
    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    f();
    PEAK.load(Ordering::Relaxed) - before
}

#[cfg(test)]
mod tests {
    use super::*;

    const THUMBNAIL: ReadOptions = {
        let mut opts = ReadOptions::ALL;
        opts.points = Some(1000);
        opts.fields = false;
        opts.triangles = Some(1000);
        opts
    };

    // a thumbnail of a 12-24 MB cloud holds its 1000 points, not the file; and a
    // compressed PCD whose header claims 2M points over a few KB of LZF (each
    // 3-byte instruction unpacking 264 bytes) holds no unpacked block
    #[test]
    fn a_read_holds_the_cloud_not_the_file() {
        let n = 2_000_000;
        let dir = env::temp_dir().join(format!("tridi-held-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let header = |data: &str| format!("FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS {n}\nDATA {data}\n").into_bytes();
        let mut binary = header("binary");
        binary.resize(binary.len() + n * 12, 1);
        let total = n * 12;
        // whole back references, then single-byte literals
        let refs = (total - 1).div_euclid(264);
        let mut lzf = vec![0, 1];
        for _ in 0..refs {
            lzf.extend([7 << 5, 255, 0]);
        }
        for _ in 0..total - 1 - refs * 264 {
            lzf.extend([0, 1]);
        }
        let mut compressed = header("binary_compressed");
        compressed.extend(u32::try_from(lzf.len()).unwrap().to_le_bytes());
        compressed.extend(u32::try_from(total).unwrap().to_le_bytes());
        compressed.extend(lzf);
        let mut ply = format!(
            "ply\nformat binary_little_endian 1.0\nelement vertex {n}\nproperty float x\nproperty float y\nproperty float z\nend_header\n"
        )
        .into_bytes();
        ply.resize(ply.len() + n * 12, 1);
        let xyz = "1 2 3\n".repeat(n).into_bytes();
        let off_cloud = format!("OFF\n{n} 0 0\n{}", "1 2 3\n".repeat(n)).into_bytes();
        let (mesh_ply, faces_first, mesh_off) = grid(700);
        // a welded mesh holds 4 bytes per vertex besides the budget's: where
        // each went, for the faces that name it (`weld.rs`)
        let per_vertex = 4 * 700 * 700;
        for (name, file, also) in [
            ("binary.pcd", binary, 0),
            ("compressed.pcd", compressed, 0),
            ("binary.ply", ply, 0),
            ("text.xyz", xyz, 0),
            ("cloud.off", off_cloud, 0),
            ("mesh.ply", mesh_ply, per_vertex),
            ("faces_first.ply", faces_first, per_vertex),
            ("mesh.off", mesh_off, per_vertex),
        ] {
            let path = dir.join(name);
            fs::write(&path, file).unwrap();
            let held = peak(|| {
                let (c, _) = load_cloud_with_fields(&path, THUMBNAIL).unwrap();
                assert!(c.points.len() < 3600, "{name}: {} points", c.points.len());
                let triangles = c.faces.map_or(0, |f| f.as_chunks::<3>().0.len());
                assert!(triangles < 1200, "{name}: {triangles} triangles");
            });
            assert!(held < (1 << 20) + also, "{name}: {held} bytes held at once");
        }
        // 256 MiB with no newline, read a line at a time: an error that names
        // the line, holding a line's cap, not the file
        let ascii_pcd = "FIELDS x y z\nSIZE 4 4 4\nTYPE F F F\nPOINTS 1\nDATA ascii\n";
        let ascii_ply = "ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n";
        for (name, head, line) in [("long.xyz", "", 1), ("long.pcd", ascii_pcd, 6), ("long.ply", ascii_ply, 8)] {
            let path = dir.join(name);
            let mut f = fs::File::create(&path).unwrap();
            f.write_all(head.as_bytes()).unwrap();
            f.set_len(256 << 20).unwrap();
            drop(f);
            let mut error = String::new();
            let held = peak(|| error = load_cloud_with_fields(&path, THUMBNAIL).unwrap_err().to_string());
            assert!(error.contains(&format!("line {line} ")), "{name}: {error}");
            assert!(held < 4 << 20, "{name}: {held} bytes held at once");
        }
        // a full read of colored points holds 12 bytes of position and 3 of
        // color a point, the colors as the file's bytes
        let path = dir.join("rgb.pcd");
        let mut rgb = format!("FIELDS x y z rgb\nSIZE 4 4 4 4\nTYPE F F F U\nPOINTS {n}\nDATA binary\n").into_bytes();
        rgb.resize(rgb.len() + n * 16, 1);
        fs::write(&path, rgb).unwrap();
        let held = peak(|| {
            let (c, _) = load_cloud_with_fields(&path, ReadOptions::ALL).unwrap();
            assert_eq!(c.colors.map(|c| c.len()), Some(n));
        });
        assert!(held < n * 16, "rgb.pcd: {held} bytes held at once for {n} points");
        // the window's read of an ascii PCD with 64 scalar fields whose rows
        // are 2 bytes: each is a point of 268 bytes, all NaN, and a budget
        // of bytes holds that budget, not 134 times the file
        let path = dir.join("fields.pcd");
        let names: Vec<String> = (0..64).map(|i| format!("f{i}")).collect();
        let k = names.len() + 3;
        let fields_head = format!(
            "FIELDS x y z {}\nSIZE{}\nTYPE{}\nPOINTS {n}\nDATA ascii\n",
            names.join(" "),
            " 4".repeat(k),
            " F".repeat(k)
        );
        fs::write(&path, fields_head + &"0\n".repeat(n)).unwrap();
        let mut window = ReadOptions::ALL;
        window.bytes = Some(1 << 20);
        let held = peak(|| drop(load_cloud_with_fields(&path, window)));
        assert!(held < 2 << 20, "fields.pcd: {held} bytes held at once");
        // a welded mesh keeps what the weld holds, nothing reserved besides:
        // 100k vertex rows (6 bytes each) under a header that claims a
        // million, with room for them all in the budget
        let path = dir.join("claims.ply");
        let header = "ply\nformat ascii 1.0\nelement vertex 1000000\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n";
        fs::write(&path, header.to_owned() + &"0 0 0\n".repeat(100_000)).unwrap();
        let mut budget = ReadOptions::ALL;
        budget.triangles = Some(1_000_000);
        let held = peak(|| drop(load_cloud_with_fields(&path, budget)));
        assert!(held < 4 << 20, "claims.ply: {held} bytes held at once");
        fs::remove_dir_all(dir).unwrap();
    }

    /// A `k` x `k` grid of vertices, two triangles a cell, as a binary PLY,
    /// the same with its faces before its vertices, and an ascii OFF.
    #[expect(clippy::integer_division, reason = "a vertex's row in the grid")]
    fn grid(k: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let tris: Vec<[u32; 3]> = (0..k - 1)
            .flat_map(|y| (0..k - 1).map(move |x| y * k + x))
            .flat_map(|i| [[i, i + 1, i + k + 1], [i, i + k + 1, i + k]])
            .collect();
        let vertices = || (0..k * k).map(|i| [i % k, i / k, 0].map(|c| f32::from(u16::try_from(c).unwrap())));
        let vertex_head = format!("element vertex {}\nproperty float x\nproperty float y\nproperty float z\n", k * k);
        let face_head = format!("element face {}\nproperty list uchar int vertex_indices\n", tris.len());
        let head = |a: &str, b: &str| format!("ply\nformat binary_little_endian 1.0\n{a}{b}end_header\n").into_bytes();
        let (mut vertex_rows, mut face_rows) = (vec![], vec![]);
        let mut off = format!("OFF\n{} {} 0\n", k * k, tris.len());
        for v in vertices() {
            vertex_rows.extend(v.iter().flat_map(|c| c.to_le_bytes()));
            writeln!(off, "{} {} {}", v[0], v[1], v[2]).unwrap();
        }
        for t in &tris {
            face_rows.push(3);
            face_rows.extend(t.iter().flat_map(|i| i.to_le_bytes()));
            writeln!(off, "3 {} {} {}", t[0], t[1], t[2]).unwrap();
        }
        let ply = [head(&vertex_head, &face_head), vertex_rows.clone(), face_rows.clone()].concat();
        let faces_first = [head(&face_head, &vertex_head), face_rows, vertex_rows].concat();
        (ply, faces_first, off.into_bytes())
    }
}
