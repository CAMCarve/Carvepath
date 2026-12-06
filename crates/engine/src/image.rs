//! Grayscale images as toolpath sources: a relief (white high, black low)
//! for 3D roughing and finishing, and a photo for Photo V-carve.
//!
//! An image is decoded (PNG of any depth or colour type, or JPEG), turned to
//! gray, shrunk to at most KEEP_PIXELS on its long side, and that gray image
//! is kept in the design (compressed) so the exporter, which may not read
//! files, computes from exactly what the command did.

use serde::{Deserialize, Serialize};

use crate::ops::{Move, Operation, Pass, Tool, ToolKind};
use crate::relief::Heightmap;
use crate::{err, simplify, Error};

/// The long side images are kept at, pixels.
pub const KEEP_PIXELS: usize = 1024;

/// Where kept images live in the design's metadata.
pub const IMAGES_KEY: &str = "org.carvepath.images";
/// Where the V-Carve plugin (before the Carvepath rename) kept images.
pub const LEGACY_IMAGES_KEY: &str = "org.vcarve-plugin.images";

/// Images kept, newest first, within KEEP_BYTES of encoded data (a design
/// command's parameters are limited to 1 MiB).
/// A design's properties are limited to 256 KiB in all: the images kept
/// share KEEP_BYTES (each shrunk to fit beside the others in use).
pub const KEEP_BYTES: usize = 170_000;

/// A gray image, rows from the top, values 0 (black) to 65535 (white).
#[derive(Debug, Clone, PartialEq)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u16>,
    /// Came from a 16-bit image: kept at 16 bits (else 8).
    pub deep: bool,
}

impl Gray {
    /// Decode a PNG or JPEG file's bytes.
    pub fn decode(bytes: &[u8]) -> Result<Gray, Error> {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            decode_png(bytes)
        } else if bytes.starts_with(&[0xFF, 0xD8]) {
            decode_jpeg(bytes)
        } else {
            err("not a PNG or JPEG image")
        }
    }

    /// Value 0..1 at a point in pixel coordinates (x right, y down; pixel
    /// centres at whole numbers), bilinear, clamped at the edges.
    pub fn at(&self, x: f64, y: f64) -> f64 {
        let x = x.clamp(0.0, (self.w - 1) as f64);
        let y = y.clamp(0.0, (self.h - 1) as f64);
        let (i, j) = (x.floor() as usize, y.floor() as usize);
        let (i1, j1) = ((i + 1).min(self.w - 1), (j + 1).min(self.h - 1));
        let (tx, ty) = (x - i as f64, y - j as f64);
        let p = |i: usize, j: usize| self.px[j * self.w + i] as f64 / 65535.0;
        let a = p(i, j) * (1.0 - tx) + p(i1, j) * tx;
        let b = p(i, j1) * (1.0 - tx) + p(i1, j1) * tx;
        a * (1.0 - ty) + b * ty
    }

    /// Shrunk (box-averaged) so the long side is at most `max` pixels.
    pub fn shrink_to(&self, max: usize) -> Gray {
        self.shrink(max, false)
    }

    /// Shrunk keeping each block's brightest pixel: for reliefs, where a thin
    /// ridge must not be averaged away (the tool would cut through it).
    pub fn shrink_max(&self, max: usize) -> Gray {
        self.shrink(max, true)
    }

    fn shrink(&self, max: usize, brightest: bool) -> Gray {
        let long = self.w.max(self.h);
        if long <= max {
            return self.clone();
        }
        let f = long as f64 / max as f64;
        let (w, h) = (((self.w as f64 / f).round() as usize).max(1), ((self.h as f64 / f).round() as usize).max(1));
        let mut px = Vec::with_capacity(w * h);
        for j in 0..h {
            let (y0, y1) = (j * self.h / h, ((j + 1) * self.h / h).max(j * self.h / h + 1));
            for i in 0..w {
                let (x0, x1) = (i * self.w / w, ((i + 1) * self.w / w).max(i * self.w / w + 1));
                let mut s = 0u64;
                let mut m = 0u16;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let v = self.px[y * self.w + x];
                        s += v as u64;
                        m = m.max(v);
                    }
                }
                px.push(if brightest { m } else { (s / ((y1 - y0) * (x1 - x0)) as u64) as u16 });
            }
        }
        Gray { w, h, px, deep: self.deep }
    }

    /// Kept form: JSON with the pixels (8 bits, or 16 as a high-byte plane
    /// then a low-byte plane), each row as differences from the row above,
    /// deflated and base64'd.
    pub fn encode(&self) -> serde_json::Value {
        let bytes = if self.deep { 2 } else { 1 };
        let q: Vec<u16> = self.px.iter().map(|&v| if self.deep { v } else { (v as u32 * 255 / 65535) as u16 }).collect();
        let n = q.len();
        let mut raw = vec![0u8; n * bytes];
        for k in 0..n {
            let up = if k >= self.w { q[k - self.w] } else { 0 };
            let d = q[k].wrapping_sub(up);
            if self.deep {
                raw[k] = (d >> 8) as u8;
                raw[n + k] = d as u8;
            } else {
                raw[k] = d as u8;
            }
        }
        let z = miniz_oxide::deflate::compress_to_vec(&raw, 7);
        serde_json::json!({ "w": self.w, "h": self.h, "bits": bytes * 8, "z": crate::relief::b64_encode(&z) })
    }

    pub fn decode_kept(v: &serde_json::Value) -> Option<Gray> {
        let (w, h) = (v["w"].as_u64()? as usize, v["h"].as_u64()? as usize);
        let z = crate::relief::b64_decode(v["z"].as_str()?)?;
        let raw = miniz_oxide::inflate::decompress_to_vec(&z).ok()?;
        let deep = v["bits"].as_u64() == Some(16);
        let n = w * h;
        if raw.len() != n * if deep { 2 } else { 1 } {
            return None;
        }
        let mut q = vec![0u16; n];
        for k in 0..n {
            let d = if deep { (raw[k] as u16) << 8 | raw[n + k] as u16 } else { (raw[k] as u16).wrapping_sub(0) };
            let up = if k >= w { q[k - w] } else { 0 };
            q[k] = if deep { d.wrapping_add(up) } else { (d as u8).wrapping_add(up as u8) as u16 };
        }
        let px = if deep { q } else { q.iter().map(|&v| v * 257).collect() };
        Some(Gray { w, h, px, deep })
    }
}

fn luminance(r: f64, g: f64, b: f64) -> f64 {
    0.299 * r + 0.587 * g + 0.114 * b
}

fn decode_png(bytes: &[u8]) -> Result<Gray, Error> {
    let mut dec = png::Decoder::new(bytes);
    dec.set_transformations(png::Transformations::EXPAND);
    let mut reader = dec.read_info().map_err(|e| Error(format!("PNG: {e}")))?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| Error(format!("PNG: {e}")))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let sixteen = info.bit_depth == png::BitDepth::Sixteen;
    let ch = info.color_type.samples();
    let sample = |k: usize| -> f64 {
        if sixteen { u16::from_be_bytes([buf[2 * k], buf[2 * k + 1]]) as f64 / 65535.0 } else { buf[k] as f64 / 255.0 }
    };
    let mut px = Vec::with_capacity(w * h);
    for p in 0..w * h {
        let b = p * ch;
        let v = match ch {
            1 | 2 => sample(b),
            _ => luminance(sample(b), sample(b + 1), sample(b + 2)),
        };
        // Transparent pixels count as black (the background).
        let a = match ch {
            2 => sample(b + 1),
            4 => sample(b + 3),
            _ => 1.0,
        };
        px.push(((v * a) * 65535.0).round() as u16);
    }
    Ok(Gray { w, h, px, deep: sixteen })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Gray, Error> {
    let mut dec = jpeg_decoder::Decoder::new(bytes);
    let data = dec.decode().map_err(|e| Error(format!("JPEG: {e}")))?;
    let info = dec.info().ok_or_else(|| Error("JPEG: no image information".into()))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let deep = info.pixel_format == jpeg_decoder::PixelFormat::L16;
    let px = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => data.iter().map(|&v| v as u16 * 257).collect(),
        jpeg_decoder::PixelFormat::L16 => data.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect(),
        jpeg_decoder::PixelFormat::RGB24 => data
            .chunks(3)
            .map(|c| (luminance(c[0] as f64, c[1] as f64, c[2] as f64) / 255.0 * 65535.0).round() as u16)
            .collect(),
        jpeg_decoder::PixelFormat::CMYK32 => data
            .chunks(4)
            .map(|c| {
                let k = 1.0 - c[3] as f64 / 255.0;
                let rgb = [0, 1, 2].map(|i| (1.0 - c[i] as f64 / 255.0) * k);
                (luminance(rgb[0], rgb[1], rgb[2]) * 65535.0).round() as u16
            })
            .collect(),
    };
    Ok(Gray { w, h, px, deep })
}

/// Metadata values keeping a shrunk image, for `document.metadata.set`
/// `values`. Kept images no toolpath uses (not in `wanted`) are removed.
/// `meta`: the design's whole metadata object.
pub fn keep_image(meta: &serde_json::Value, key: &str, g: &Gray, wanted: &[String]) -> serde_json::Map<String, serde_json::Value> {
    crate::store::put_wanted(meta, IMAGES_KEY, key, &g.encode().to_string(), wanted, KEEP_BYTES)
}

pub fn kept_image(meta: &serde_json::Value, key: &str) -> Option<Gray> {
    let kept = crate::store::get(meta, IMAGES_KEY, key).or_else(|| crate::store::get(meta, LEGACY_IMAGES_KEY, key))?;
    Gray::decode_kept(&serde_json::from_str(&kept).ok()?)
}

/// The key an image file is kept under.
pub fn image_key(path: &str) -> String {
    format!("img:{}", path.trim())
}

/// How many characters a new image may take, next to the other images that
/// toolpaths still use.
pub fn budget_for(meta: &serde_json::Value, others: &[String]) -> usize {
    KEEP_BYTES.saturating_sub(crate::store::sizes(meta, IMAGES_KEY, others)).max(30_000)
}

/// Shrink an image for keeping until it fits `max_chars`. Each kept pixel is
/// the brightest of the pixels it stands for, so a relief's thin ridges stay
/// (the tool won't cut through them); a photo's thin dark lines lighten a
/// little.
pub fn for_keeping(g: &Gray, max_chars: usize) -> Gray {
    let mut long = KEEP_PIXELS;
    loop {
        let k = g.shrink_max(long);
        let size = k.encode()["z"].as_str().map_or(0, str::len) + 40;
        if size <= max_chars || long <= 64 {
            return k;
        }
        long = ((long as f64) * 0.9 * ((max_chars as f64 / size as f64).sqrt()).min(1.0)) as usize;
    }
}

// ------------------------------------------------------------- placement ----

/// Where an image lies on the stock.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ImagePlace {
    /// The image file, in the plugin's "images" folder.
    pub image: String,
    /// Width on the stock, mm (the height follows the image's proportions).
    pub width: f64,
    /// Lower-left corner on the stock, mm.
    pub x: f64,
    pub y: f64,
    /// Swap black and white.
    pub invert: bool,
}

impl Default for ImagePlace {
    fn default() -> Self {
        ImagePlace { image: String::new(), width: 100.0, x: 0.0, y: 0.0, invert: false }
    }
}

impl ImagePlace {
    pub fn check(&self) -> Result<(), Error> {
        if self.image.trim().is_empty() {
            return err("no image named");
        }
        if !(self.width > 0.0) {
            return err("image width must be above 0");
        }
        Ok(())
    }
    pub fn height(&self, g: &Gray) -> f64 {
        self.width * g.h as f64 / g.w as f64
    }
    /// mm per pixel.
    pub fn pixel(&self, g: &Gray) -> f64 {
        self.width / g.w as f64
    }
    /// Value 0..1 (inverted if asked) at a stock point; None outside the image.
    pub fn value(&self, g: &Gray, x: f64, y: f64) -> Option<f64> {
        let p = self.pixel(g);
        let (u, v) = ((x - self.x) / p - 0.5, (self.y + self.height(g) - y) / p - 0.5);
        if u < -0.5 || v < -0.5 || u > g.w as f64 - 0.5 || v > g.h as f64 - 0.5 {
            return None;
        }
        let a = g.at(u, v);
        Some(if self.invert { 1.0 - a } else { a })
    }
}

/// A grayscale image as a relief: white at the stock top (less
/// `top_offset`), black `depth` below it.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ImageRelief {
    #[serde(flatten)]
    pub place: ImagePlace,
    /// Height from black to white, mm.
    pub depth: f64,
}

impl Default for ImageRelief {
    fn default() -> Self {
        ImageRelief { place: ImagePlace::default(), depth: 3.0 }
    }
}

impl ImageRelief {
    /// The relief as a height map, sampled every `res` mm (0: from the image's
    /// pixels, no finer than a 24th of the tool and about 600 across... at
    /// most one sample per pixel).
    pub fn heightmap(&self, g: &Gray, resolution: f64, top_offset: f64, tool_diameter: f64) -> Result<Heightmap, Error> {
        self.heightmap_detail(g, resolution, 1.0, top_offset, tool_diameter)
    }

    /// [`Self::heightmap`] with `detail` times the standard samples across (automatic resolution).
    pub fn heightmap_detail(&self, g: &Gray, resolution: f64, detail: f64, top_offset: f64, tool_diameter: f64) -> Result<Heightmap, Error> {
        self.place.check()?;
        if !(self.depth > 0.0) {
            return err("relief depth must be above 0");
        }
        let (w, h) = (self.place.width, self.place.height(g));
        let res = if resolution > 0.0 {
            resolution
        } else {
            {
            let k = if detail > 0.0 { detail } else { 1.0 };
            (w.max(h) / (600.0 * k)).max(tool_diameter / (24.0 * k)).max(self.place.pixel(g)).max(0.02)
        }
        };
        let mut res = res;
        while ((w / res) as usize + 1) * ((h / res) as usize + 1) > crate::relief::MAX_SAMPLES {
            res *= 1.1;
        }
        let nx = (w / res).floor() as usize + 1;
        let ny = (h / res).floor() as usize + 1;
        let (x0, y0) = (self.place.x + (w - (nx - 1) as f64 * res) / 2.0, self.place.y + (h - (ny - 1) as f64 * res) / 2.0);
        let floor = -self.depth - top_offset;
        // Each sample takes the highest pixel within half a spacing of it, so
        // ridges thinner than the spacing (a whisker, a hairline) still stop
        // the tool rather than falling between samples.
        let px = self.place.pixel(g);
        // Pixels whose squares overlap the sample's cell.
        let reach = (res / (2.0 * px) + 0.5).ceil() as i64;
        Ok(Heightmap::from_fn(nx, ny, x0, y0, res, |x, y| {
            let Some(mut v) = self.place.value(g, x, y) else { return floor };
            if reach > 0 {
                let (u, w) = ((x - self.place.x) / px - 0.5, (self.place.y + self.place.height(g) - y) / px - 0.5);
                let (ci, cj) = (u.round() as i64, w.round() as i64);
                for j in (cj - reach).max(0)..=(cj + reach).min(g.h as i64 - 1) {
                    for i in (ci - reach).max(0)..=(ci + reach).min(g.w as i64 - 1) {
                        let p = g.px[j as usize * g.w + i as usize] as f64 / 65535.0;
                        v = v.max(if self.place.invert { 1.0 - p } else { p });
                    }
                }
            }
            (v - 1.0) * self.depth - top_offset
        }))
    }
}

// ----------------------------------------------------------- photo v-carve ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LineDir {
    #[default]
    X,
    Y,
}

/// Photo V-carve: raster grooves cut with a V-bit, deeper (so wider and
/// darker) where the image is dark.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PhotoParams {
    pub tool: Tool,
    #[serde(flatten)]
    pub place: ImagePlace,
    /// Distance between grooves, mm.
    pub line_spacing: f64,
    /// Depth for black, mm (0: grooves just touch at black).
    pub max_depth: f64,
    /// Depth for white, mm (0: no cut at white).
    pub min_depth: f64,
    pub direction: LineDir,
    /// Lift over white runs at least this long, mm.
    pub lift_length: f64,
}

impl Default for PhotoParams {
    fn default() -> Self {
        PhotoParams {
            tool: Tool { kind: ToolKind::VBit, angle_deg: 60.0, ..Tool::default() },
            place: ImagePlace::default(),
            line_spacing: 1.0,
            max_depth: 0.0,
            min_depth: 0.0,
            direction: LineDir::X,
            lift_length: 2.0,
        }
    }
}

impl PhotoParams {
    /// The depth for black: as given, or where neighbouring grooves meet.
    pub fn black_depth(&self) -> f64 {
        if self.max_depth > 0.0 { self.max_depth } else { self.line_spacing / (2.0 * self.tool.tan_half()) }
    }
}

/// Clearance over the stock for hops between grooves, mm.
const HOP: f64 = 0.5;

pub fn photo_vcarve(g: &Gray, p: &PhotoParams) -> Result<Operation, Error> {
    p.place.check()?;
    if p.tool.kind != ToolKind::VBit || !(p.tool.angle_deg > 0.0 && p.tool.angle_deg < 180.0) {
        return err("Photo V-carve needs a V-bit (angle between 0 and 180 degrees)");
    }
    if !(p.line_spacing > 0.0) {
        return err("line spacing must be above 0");
    }
    let deep = p.black_depth();
    if p.min_depth < 0.0 || p.min_depth > deep {
        return err("min_depth must be between 0 and the black depth");
    }
    let (w, h) = (p.place.width, p.place.height(g));
    let along_y = p.direction == LineDir::Y;
    let (span_u, span_v) = if along_y { (h, w) } else { (w, h) };
    let step = (p.place.pixel(g) / 2.0).max(0.02);
    let lines = (span_v / p.line_spacing).floor() as usize;
    if lines == 0 {
        return err("the image is narrower than one line spacing");
    }
    let nu = (span_u / step).ceil() as usize + 1;
    let tol = 0.005;
    let mut moves: Vec<Move> = Vec::new();
    for k in 0..lines {
        let v = (k as f64 + 0.5) * p.line_spacing + (span_v - lines as f64 * p.line_spacing) / 2.0;
        let forward = k % 2 == 0;
        // Depths along the line.
        let pts: Vec<[f64; 3]> = (0..nu)
            .map(|i| {
                let i = if forward { i } else { nu - 1 - i };
                let u = (i as f64 * step).min(span_u);
                let (x, y) = if along_y { (p.place.x + v, p.place.y + u) } else { (p.place.x + u, p.place.y + v) };
                let val = p.place.value(g, x, y).unwrap_or(1.0);
                let dark = 1.0 - val;
                let d = if dark <= 1e-3 && p.min_depth <= 0.0 { 0.0 } else { p.min_depth + dark * (deep - p.min_depth) };
                [x, y, -d]
            })
            .collect();
        // Runs that cut, split at white stretches longer than lift_length.
        let mut runs: Vec<Vec<[f64; 3]>> = Vec::new();
        let mut cur: Vec<[f64; 3]> = Vec::new();
        let mut white: Vec<[f64; 3]> = Vec::new();
        for q in pts {
            if q[2] < -1e-4 {
                if !white.is_empty() {
                    let len = white.len() as f64 * step;
                    if len >= p.lift_length && !cur.is_empty() {
                        runs.push(std::mem::take(&mut cur));
                    } else if !cur.is_empty() {
                        cur.extend(white.iter().copied());
                    }
                    white.clear();
                }
                cur.push(q);
            } else {
                white.push(q);
            }
        }
        if !cur.is_empty() {
            runs.push(cur);
        }
        for run in runs {
            let run = simplify(&run, tol);
            let s = run[0];
            // Hop over to the run's start at clearance, then down into it.
            match moves.last().map(|m| m.to) {
                None => moves.push(Move { to: [s[0], s[1], HOP], rapid: true }),
                Some(last) => {
                    moves.push(Move { to: [last[0], last[1], HOP], rapid: true });
                    moves.push(Move { to: [s[0], s[1], HOP], rapid: true });
                }
            }
            for q in run {
                moves.push(Move { to: q, rapid: false });
            }
        }
    }
    if moves.is_empty() {
        return err("the image is white throughout: nothing to carve");
    }
    // The writer feeds down to a pass's first point: start at the hop height.
    let mut tool = p.tool.clone();
    tool.pass_depth = deep;
    Ok(Operation { name: "Photo V-carve".into(), tool, passes: vec![Pass { moves }], warnings: Vec::new(), dwell_s: 0.0 })
}
