//! A model's size, read before the slicer runs (job-lifecycle spec,
//! "Slicing"): the bounding box of an STL (binary or ASCII) or a 3MF, and
//! whether it fits a build volume as it is or turned by multiples of 90°.
//! Pure: no I/O. A STEP file is not measured here; the slicer measures it,
//! and the G-code check after slicing still applies.

use std::io::Read;

/// The format of a model file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// STL, binary or ASCII.
    Stl,
    /// 3MF (a zip holding `3D/*.model`).
    #[serde(rename = "3mf")]
    ThreeMf,
    /// STEP (a `cad` file).
    Step,
}

impl Format {
    /// The file extension the slicer is given.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Stl => "stl",
            Format::ThreeMf => "3mf",
            Format::Step => "step",
        }
    }

    /// The format of `bytes`, named `name`, of file kind `kind` (`mesh` or
    /// `cad`). A zip is a 3MF; a `cad` file is STEP; anything else that is
    /// a mesh is STL.
    pub fn detect(kind: &str, name: &str, bytes: &[u8]) -> Option<Format> {
        let lower = name.to_ascii_lowercase();
        match kind {
            "cad" => Some(Format::Step),
            "mesh" if bytes.starts_with(b"PK\x03\x04") || lower.ends_with(".3mf") => {
                Some(Format::ThreeMf)
            }
            "mesh" => Some(Format::Stl),
            _ => None,
        }
    }
}

/// The size of a model's bounding box, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    /// Along X.
    pub x: f64,
    /// Along Y.
    pub y: f64,
    /// Along Z.
    pub z: f64,
}

/// Why a model could not be measured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unreadable(pub String);

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Default)]
struct Bounds {
    min: [f64; 3],
    max: [f64; 3],
    any: bool,
}

impl Bounds {
    fn add(&mut self, p: [f64; 3]) -> Result<(), Unreadable> {
        if p.iter().any(|v| !v.is_finite()) {
            return Err(Unreadable(
                "the model has a point that is not a number".into(),
            ));
        }
        if !self.any {
            self.min = p;
            self.max = p;
            self.any = true;
        } else {
            for (i, v) in p.into_iter().enumerate() {
                self.min[i] = self.min[i].min(v);
                self.max[i] = self.max[i].max(v);
            }
        }
        Ok(())
    }

    fn size(&self) -> Result<Size, Unreadable> {
        if !self.any {
            return Err(Unreadable("the model has no geometry".into()));
        }
        Ok(Size {
            x: self.max[0] - self.min[0],
            y: self.max[1] - self.min[1],
            z: self.max[2] - self.min[2],
        })
    }
}

/// The bounding box of a model. `None` for STEP (not measured here).
pub fn measure(format: Format, bytes: &[u8]) -> Result<Option<Size>, Unreadable> {
    match format {
        Format::Stl => stl(bytes).map(Some),
        Format::ThreeMf => three_mf(bytes).map(Some),
        Format::Step => Ok(None),
    }
}

fn stl(bytes: &[u8]) -> Result<Size, Unreadable> {
    // A binary STL is an 80-byte header, a triangle count and 50 bytes per
    // triangle; an ASCII one starts with `solid` and has `vertex` lines. A
    // binary header may also start with `solid`, so the size decides.
    if bytes.len() >= 84 {
        let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        if n.checked_mul(50).and_then(|b| b.checked_add(84)) == Some(bytes.len()) {
            return binary_stl(&bytes[84..], n);
        }
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Unreadable("the file is not an STL (binary or ASCII) or a 3MF".into()))?;
    if !text.trim_start().starts_with("solid") {
        return Err(Unreadable(
            "the file is not an STL (binary or ASCII) or a 3MF".into(),
        ));
    }
    let mut b = Bounds::default();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next() == Some("vertex") {
            let mut p = [0f64; 3];
            for v in &mut p {
                *v = words
                    .next()
                    .and_then(|w| w.parse().ok())
                    .ok_or_else(|| Unreadable("an STL vertex line is not three numbers".into()))?;
            }
            b.add(p)?;
        }
    }
    b.size()
}

fn binary_stl(body: &[u8], n: usize) -> Result<Size, Unreadable> {
    let mut b = Bounds::default();
    for t in 0..n {
        let tri = &body[t * 50..t * 50 + 50];
        // 12 bytes of normal, then three vertices of three f32.
        for v in 0..3 {
            let mut p = [0f64; 3];
            for (i, c) in p.iter_mut().enumerate() {
                let o = 12 + v * 12 + i * 4;
                *c = f64::from(f32::from_le_bytes([
                    tri[o],
                    tri[o + 1],
                    tri[o + 2],
                    tri[o + 3],
                ]));
            }
            b.add(p)?;
        }
    }
    b.size()
}

/// The most a 3MF's model parts may hold once unpacked (a zip bomb stops
/// here).
const MAX_3MF_MODEL_BYTES: u64 = 512 * 1024 * 1024;

fn three_mf(bytes: &[u8]) -> Result<Size, Unreadable> {
    let bad = |why: &str| Unreadable(format!("the 3MF could not be read: {why}"));
    let mut zip =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| bad("not a zip"))?;
    let mut b = Bounds::default();
    let mut budget = MAX_3MF_MODEL_BYTES;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| bad("a damaged entry"))?;
        let name = entry
            .name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        if !name.ends_with(".model") {
            continue;
        }
        let mut text = String::new();
        (&mut entry)
            .take(budget + 1)
            .read_to_string(&mut text)
            .map_err(|_| bad("a model part is not UTF-8 text"))?;
        if text.len() as u64 > budget {
            return Err(bad("its model parts are too large"));
        }
        budget -= text.len() as u64;
        vertices(&text, &mut b)?;
    }
    b.size()
}

/// Every `<vertex x=".." y=".." z=".."/>` of a 3MF model part. Build item
/// and component transforms are not applied: the box is of the meshes as
/// stored, which is how the slicer places a single object.
fn vertices(text: &str, b: &mut Bounds) -> Result<(), Unreadable> {
    let mut rest = text;
    while let Some(at) = rest.find("<vertex") {
        rest = &rest[at + "<vertex".len()..];
        let end = rest.find('>').unwrap_or(rest.len());
        let tag = &rest[..end];
        let mut p = [0f64; 3];
        for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
            p[i] = attr(tag, axis)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| Unreadable("a 3MF vertex lacks x, y or z".into()))?;
        }
        b.add(p)?;
        rest = &rest[end..];
    }
    Ok(())
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let at = from + i;
        let before_ok = at == 0 || tag.as_bytes()[at - 1].is_ascii_whitespace();
        let after = tag[at + name.len()..].trim_start();
        if before_ok && let Some(after) = after.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next()?;
            if quote == '"' || quote == '\'' {
                let body = &after[1..];
                return body.find(quote).map(|e| &body[..e]);
            }
        }
        from = at + name.len();
    }
    None
}

/// A turn of the model by 90° about one axis, as the slicer is told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Turn {
    /// About X.
    X,
    /// About Y.
    Y,
    /// About Z.
    Z,
}

/// Slack for rounding, mm.
const EPS: f64 = 0.01;

/// The turns (applied in order) that make `size` fit `volume`, the
/// fewest first: none if it fits as it is. `None` if it fits in no
/// orientation turned by multiples of 90°.
pub fn fit(size: Size, volume: [f64; 3]) -> Option<Vec<Turn>> {
    let fits = |s: [f64; 3]| (0..3).all(|i| s[i] <= volume[i] + EPS);
    let Size { x, y, z } = size;
    // Each turn of 90° swaps two of the box's sides; two turns give the
    // other two orders.
    let options: [(&[Turn], [f64; 3]); 6] = [
        (&[], [x, y, z]),
        (&[Turn::Z], [y, x, z]),
        (&[Turn::X], [x, z, y]),
        (&[Turn::Y], [z, y, x]),
        (&[Turn::X, Turn::Z], [z, x, y]),
        (&[Turn::Y, Turn::Z], [y, z, x]),
    ];
    options
        .into_iter()
        .find(|(_, s)| fits(*s))
        .map(|(t, _)| t.to_vec())
}
