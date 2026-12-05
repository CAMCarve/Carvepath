//! 3D machining of a model (a mesh or solid body): 3D roughing (Z-level
//! clearing that leaves an allowance) and 3D finishing (raster passes that
//! follow the surface), as common in sign and relief CAM.
//!
//! The model is sampled from above into a height map, so anything a 3-axis
//! tool can't reach (undercuts) is simply bridged over. Places where the model
//! has no surface count as its lowest point: the background a relief sits on.
//!
//! Toolpath coordinates: machine XY in mm, Z0 = top of the stock, cutting
//! down into negative Z. The model's top sits at Z0 (less `top_offset`).

use serde::{Deserialize, Serialize};

use crate::clearing::pocket as concentric_loops;
use crate::ops::{pass_depths, ramp_closed, Move, Operation, Pass, Tool, ToolKind};
use crate::{err, point_in_loop, simplify, Error, P2};

/// How the model is placed in the stock.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ReliefSource {
    /// Scale applied to the model in X, Y and Z, about its lowest XY corner.
    pub scale: f64,
    /// Extra scale on Z only (a flatter or deeper relief).
    pub z_scale: f64,
    /// How far below the stock top the model's highest point sits, mm.
    pub top_offset: f64,
    /// Height-map spacing in toolpath mm (0: chosen from the size and tool:
    /// about 600 samples across, no finer than a 24th of the tool).
    pub resolution: f64,
    /// With an automatic resolution: samples across, relative to the standard 600 (the job's
    /// modeling resolution).
    pub detail: f64,
}

impl Default for ReliefSource {
    fn default() -> Self {
        ReliefSource { scale: 1.0, z_scale: 1.0, top_offset: 0.0, resolution: 0.0, detail: 1.0 }
    }
}

/// Where to sample the model: points (x0 + i d, y0 + j d), model coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSpec {
    pub nx: usize,
    pub ny: usize,
    pub x0: f64,
    pub y0: f64,
    pub d: f64,
}

impl GridSpec {
    pub fn count(&self) -> usize {
        self.nx * self.ny
    }
    /// Sample point k (row-major from the bottom row), model coordinates.
    pub fn point(&self, k: usize) -> P2 {
        [self.x0 + (k % self.nx) as f64 * self.d, self.y0 + (k / self.nx) as f64 * self.d]
    }
}

/// The most samples a model is read at.
pub const MAX_SAMPLES: usize = 1_500_000;

impl ReliefSource {
    pub fn check(&self) -> Result<(), Error> {
        if !(self.scale > 0.0) || !(self.z_scale > 0.0) {
            return err("scale and z_scale must be above 0");
        }
        if self.top_offset < 0.0 {
            return err("top_offset can't be negative");
        }
        if self.resolution < 0.0 {
            return err("resolution can't be negative");
        }
        Ok(())
    }

    /// The sampling grid over the model's box (model coordinates), fine
    /// enough for `tool_diameter` (toolpath mm).
    pub fn grid(&self, min: [f64; 3], max: [f64; 3], tool_diameter: f64) -> Result<GridSpec, Error> {
        self.check()?;
        let (w, h) = (max[0] - min[0], max[1] - min[1]);
        if !(w > 0.0 && h > 0.0) {
            return err("the model has no extent in X or Y");
        }
        let extent = w.max(h) * self.scale;
        let mut res = if self.resolution > 0.0 {
            self.resolution
        } else {
            // About 600 samples across the model, but no finer than a 24th
            // of the tool: detail smaller than that is beyond the tool, and
            // the tool's reach in samples sets the cost.
            let k = if self.detail > 0.0 { self.detail } else { 1.0 };
            (extent / (600.0 * k)).max(tool_diameter / (24.0 * k)).max(0.02)
        };
        // Keep the sample count bounded.
        let count = |res: f64| ((w * self.scale / res).floor() as usize + 1) * ((h * self.scale / res).floor() as usize + 1);
        while count(res) > MAX_SAMPLES {
            res *= 1.1;
        }
        let d = res / self.scale;
        let nx = (w / d).floor() as usize + 1;
        let ny = (h / d).floor() as usize + 1;
        // Centre the grid on the box.
        let x0 = min[0] + (w - (nx - 1) as f64 * d) / 2.0;
        let y0 = min[1] + (h - (ny - 1) as f64 * d) / 2.0;
        Ok(GridSpec { nx, ny, x0, y0, d })
    }

    /// Turn samples (model Z of the top surface, None where there is none)
    /// into a height map in toolpath coordinates.
    pub fn heightmap(&self, g: &GridSpec, min: [f64; 3], max: [f64; 3], samples: &[Option<f64>]) -> Result<Heightmap, Error> {
        if samples.len() != g.count() {
            return err(format!("{} samples for a {}x{} grid", samples.len(), g.nx, g.ny));
        }
        let top = max[2];
        let zs = self.scale * self.z_scale;
        let map = |mz: f64| (mz.min(top) - top) * zs - self.top_offset;
        let floor = map(min[2]);
        let z: Vec<f64> = samples.iter().map(|s| s.map_or(floor, |mz| map(mz).max(floor))).collect();
        let hits = samples.iter().filter(|s| s.is_some()).count();
        if hits == 0 {
            return err("no ray from above met the model");
        }
        Ok(Heightmap {
            nx: g.nx,
            ny: g.ny,
            x0: min[0] + (g.x0 - min[0]) * self.scale,
            y0: min[1] + (g.y0 - min[1]) * self.scale,
            d: g.d * self.scale,
            floor,
            z,
        })
    }
}

/// Pull the top-surface Z out of a `view.pick` reply (`all: true`), keeping
/// only hits on `body`.
pub fn parse_pick(reply: &serde_json::Value, body: &str, rays: usize) -> Result<Vec<Option<f64>>, Error> {
    let hits = reply["hits"].as_array().ok_or_else(|| Error("view.pick gave no hits".into()))?;
    if hits.len() != rays {
        return err(format!("view.pick answered {} of {rays} rays", hits.len()));
    }
    let on_body = |h: &serde_json::Value| h["body"].as_str() == Some(body);
    Ok(hits
        .iter()
        .map(|h| {
            let first = match h {
                serde_json::Value::Array(list) => list.iter().find(|x| on_body(x)),
                serde_json::Value::Object(_) if on_body(h) => Some(h),
                _ => None,
            };
            first.and_then(|x| x["point"][2].as_f64())
        })
        .collect())
}

/// Heights on a regular grid: z[j * nx + i] at (x0 + i d, y0 + j d).
#[derive(Debug, Clone)]
pub struct Heightmap {
    pub nx: usize,
    pub ny: usize,
    pub x0: f64,
    pub y0: f64,
    pub d: f64,
    /// The background height, also used outside the grid.
    pub floor: f64,
    pub z: Vec<f64>,
}

impl Heightmap {
    pub fn from_fn(nx: usize, ny: usize, x0: f64, y0: f64, d: f64, f: impl Fn(f64, f64) -> f64) -> Heightmap {
        let mut z = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                z.push(f(x0 + i as f64 * d, y0 + j as f64 * d));
            }
        }
        let floor = z.iter().copied().fold(f64::MAX, f64::min);
        Heightmap { nx, ny, x0, y0, d, floor, z }
    }
    pub fn x(&self, i: usize) -> f64 {
        self.x0 + i as f64 * self.d
    }
    pub fn y(&self, j: usize) -> f64 {
        self.y0 + j as f64 * self.d
    }
    pub fn x_max(&self) -> f64 {
        self.x(self.nx - 1)
    }
    pub fn y_max(&self) -> f64 {
        self.y(self.ny - 1)
    }
    fn at(&self, i: i64, j: i64) -> f64 {
        if i < 0 || j < 0 || i >= self.nx as i64 || j >= self.ny as i64 {
            self.floor
        } else {
            self.z[j as usize * self.nx + i as usize]
        }
    }
    pub fn lowest(&self) -> f64 {
        self.z.iter().copied().fold(f64::MAX, f64::min)
    }

    /// The map grown by a border at least `margin` mm wide on every side, at the floor height.
    /// A body's map ends at the body's box, so without one the tool's centre never leaves the
    /// box and its far side can't come down beside the body: a band as wide as the tool's
    /// radius is left standing round the body's sides.
    pub fn with_border(&self, margin: f64) -> Heightmap {
        let k = (margin.max(0.0) / self.d).ceil() as usize;
        if k == 0 {
            return self.clone();
        }
        let (nx, ny) = (self.nx + 2 * k, self.ny + 2 * k);
        let mut z = vec![self.floor; nx * ny];
        for (j, row) in self.z.chunks(self.nx).enumerate() {
            let at = (j + k) * nx + k;
            z[at..at + self.nx].copy_from_slice(row);
        }
        let shift = k as f64 * self.d;
        Heightmap { nx, ny, x0: self.x0 - shift, y0: self.y0 - shift, d: self.d, floor: self.floor, z }
    }

    /// Where the tool's tip may go: at each grid point, the lowest tip height
    /// at which the tool (grown by `allowance`) doesn't cut into the surface.
    pub fn compensate(&self, tool: &Tool, allowance: f64) -> Heightmap {
        let r = tool.radius();
        let a = allowance.max(0.0);
        let reach = r + a;
        let k = (reach / self.d).ceil() as i64;
        // The tool's offsets: (di, dj, lift), the tip's height above a surface
        // point at that offset when the tool touches it.
        let mut kernel: Vec<(i64, i64, f64)> = Vec::new();
        for dj in -k..=k {
            for di in -k..=k {
                let dist = self.d * ((di * di + dj * dj) as f64).sqrt();
                if dist > reach + 1e-9 {
                    continue;
                }
                let lift = match tool.kind {
                    ToolKind::BallNose => (reach * reach - dist * dist).max(0.0).sqrt() - r,
                    // Any other profile: the exact shape, grown by the allowance (sampled).
                    ToolKind::BullNose | ToolKind::TaperedBallNose | ToolKind::VBit => {
                        if a <= 1e-9 {
                            -tool.profile_height(dist)
                        } else {
                            let (lo, hi) = ((dist - a).max(0.0), (dist + a).min(r));
                            let n = 24;
                            (0..=n)
                                .map(|k| lo + (hi - lo) * k as f64 / n as f64)
                                .map(|q| -tool.profile_height(q) + (a * a - (dist - q).powi(2)).max(0.0).sqrt())
                                .fold(f64::MIN, f64::max)
                        }
                    }
                    _ => {
                        if dist <= r {
                            a
                        } else {
                            (a * a - (dist - r).powi(2)).max(0.0).sqrt()
                        }
                    }
                };
                kernel.push((di, dj, lift));
            }
        }
        kernel.sort_by(|p, q| q.2.total_cmp(&p.2));
        // Highest point per 8x8 tile, to stop early where nothing nearby is high.
        const T: usize = 8;
        let (tx, ty) = (self.nx.div_ceil(T), self.ny.div_ceil(T));
        let mut tile = vec![f64::MIN; tx * ty];
        for j in 0..self.ny {
            for i in 0..self.nx {
                let t = &mut tile[(j / T) * tx + i / T];
                *t = t.max(self.z[j * self.nx + i]);
            }
        }
        let kt = (k as usize).div_ceil(T) + 1;
        let mut out = vec![0.0; self.z.len()];
        for j in 0..self.ny {
            for i in 0..self.nx {
                let (ti, tj) = (i / T, j / T);
                let mut near = self.floor;
                for b in tj.saturating_sub(kt)..(tj + kt + 1).min(ty) {
                    for c in ti.saturating_sub(kt)..(ti + kt + 1).min(tx) {
                        near = near.max(tile[b * tx + c]);
                    }
                }
                let mut best = f64::MIN;
                for &(di, dj, lift) in &kernel {
                    if near + lift <= best {
                        break;
                    }
                    best = best.max(self.at(i as i64 + di, j as i64 + dj) + lift);
                }
                out[j * self.nx + i] = best;
            }
        }
        Heightmap { z: out, floor: self.floor + a, ..self.clone() }
    }

    /// Each point raised to the highest of its 3x3 neighbourhood. Paths
    /// built on this stay clear of the surface between samples too (on a
    /// steep wall, a cell's width of material is left rather than cut).
    pub fn dilated(&self) -> Heightmap {
        let mut out = self.z.clone();
        for j in 0..self.ny as i64 {
            for i in 0..self.nx as i64 {
                let mut m = f64::MIN;
                for dj in -1..=1 {
                    for di in -1..=1 {
                        m = m.max(self.at(i + di, j + dj));
                    }
                }
                out[j as usize * self.nx + i as usize] = m;
            }
        }
        Heightmap { z: out, ..self.clone() }
    }

    /// Raised where the surface bends down between samples (a ridge, a
    /// wall's top edge): each point is lifted to where the slopes of its
    /// neighbours on either side, carried on, would put it, but never above
    /// its 3x3 neighbourhood. Straight slopes and hollows are unchanged, so
    /// interpolating between points doesn't cut under the true surface's
    /// crests.
    pub fn crest_safe(&self) -> Heightmap {
        let mut out = self.z.clone();
        for j in 0..self.ny as i64 {
            for i in 0..self.nx as i64 {
                let here = self.at(i, j);
                let mut z = here;
                let mut cap = f64::MIN;
                for dj in -1..=1 {
                    for di in -1..=1 {
                        cap = cap.max(self.at(i + di, j + dj));
                    }
                }
                for (di, dj) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1), (1, -1), (-1, 1)] {
                    let (i2, j2) = (i + 2 * di, j + 2 * dj);
                    if i2 < 0 || j2 < 0 || i2 >= self.nx as i64 || j2 >= self.ny as i64 {
                        continue;
                    }
                    z = z.max(2.0 * self.at(i + di, j + dj) - self.at(i2, j2));
                }
                out[j as usize * self.nx + i as usize] = z.min(cap).max(here);
            }
        }
        Heightmap { z: out, ..self.clone() }
    }

    /// Height at any point, interpolated (the floor outside the grid).
    pub fn sample(&self, x: f64, y: f64) -> f64 {
        let fx = (x - self.x0) / self.d;
        let fy = (y - self.y0) / self.d;
        let (i, j) = (fx.floor() as i64, fy.floor() as i64);
        let (tx, ty) = (fx - i as f64, fy - j as f64);
        let a = self.at(i, j) * (1.0 - tx) + self.at(i + 1, j) * tx;
        let b = self.at(i, j + 1) * (1.0 - tx) + self.at(i + 1, j + 1) * tx;
        a * (1.0 - ty) + b * ty
    }

    /// The highest of the four grid points around (x, y).
    fn sample_max(&self, x: f64, y: f64) -> f64 {
        let i = ((x - self.x0) / self.d).floor() as i64;
        let j = ((y - self.y0) / self.d).floor() as i64;
        self.at(i, j).max(self.at(i + 1, j)).max(self.at(i, j + 1)).max(self.at(i + 1, j + 1))
    }
}

// --------------------------------------------------------------- finishing ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RasterDir {
    /// Lines along X.
    #[default]
    X,
    /// Lines along Y.
    Y,
    /// Along X, then again along Y.
    Xy,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct FinishParams {
    /// Usually a ball nose; `tool.stepover` is the line spacing as a
    /// fraction of its diameter.
    pub tool: Tool,
    pub direction: RasterDir,
    /// Material left on the surface, mm.
    pub allowance: f64,
    /// How far the path may stray from the sampled surface when points are
    /// merged, mm.
    pub tolerance: f64,
    #[serde(flatten)]
    pub source: ReliefSource,
    /// A grayscale image as the model, instead of a body.
    pub image: Option<crate::image::ImageRelief>,
}

impl Default for FinishParams {
    fn default() -> Self {
        FinishParams {
            tool: Tool { kind: ToolKind::BallNose, diameter: 3.175, stepover: 0.1, pass_depth: 100.0, ..Tool::default() },
            direction: RasterDir::X,
            allowance: 0.0,
            tolerance: 0.005,
            source: ReliefSource::default(),
            image: None,
        }
    }
}

/// Raster lines over the whole map at spacing `s`, joined end to end into
/// one zig-zag that follows the compensated surface `zc`, also along the links.
fn raster(zc: &Heightmap, s: f64, along_y: bool) -> Vec<[f64; 3]> {
    // Work in (u, v): u along the lines, v across them.
    let (nu, nv) = if along_y { (zc.ny, zc.nx) } else { (zc.nx, zc.ny) };
    let pt = |u: usize, v: f64| -> [f64; 3] {
        let (x, y) = if along_y { (zc.x0 + v, zc.y(u)) } else { (zc.x(u), zc.y0 + v) };
        [x, y, zc.sample(x, y)]
    };
    let span = (nv - 1) as f64 * zc.d;
    let lines = (span / s).ceil().max(0.0) as usize + 1;
    let step = if lines > 1 { span / (lines - 1) as f64 } else { 0.0 };
    let mut out: Vec<[f64; 3]> = Vec::new();
    for k in 0..lines {
        let v = k as f64 * step;
        let forward = k % 2 == 0;
        if k > 0 {
            // Link from the previous line along the edge, over every grid row between.
            let u = if forward { 0 } else { nu - 1 };
            let v_prev = (k - 1) as f64 * step;
            let first = (v_prev / zc.d).floor() as usize + 1;
            let mut r = first;
            while (r as f64) * zc.d < v - 1e-9 {
                out.push(pt(u, r as f64 * zc.d));
                r += 1;
            }
        }
        let row: Vec<[f64; 3]> = (0..nu).map(|u| pt(u, v)).collect();
        if forward {
            out.extend(row);
        } else {
            out.extend(row.into_iter().rev());
        }
    }
    out
}

pub fn finishing(hm: &Heightmap, p: &FinishParams) -> Result<Operation, Error> {
    let t = &p.tool;
    if !(t.diameter > 0.0) {
        return err("tool diameter must be above 0");
    }
    if !(t.stepover > 0.0 && t.stepover <= 1.0) {
        return err("stepover must be a fraction of the diameter, above 0 and at most 1");
    }
    if p.allowance < 0.0 {
        return err("allowance can't be negative");
    }
    // Safe between samples: crests kept (crest_safe), and on slopes steeper
    // than 45 degrees, kept within one sample's height of the neighbourhood's
    // highest point (a wall's top edge can fall anywhere between samples).
    let raw = hm.compensate(t, p.allowance);
    let crest = raw.crest_safe();
    let dil = raw.dilated();
    let zc = Heightmap { z: crest.z.iter().zip(&dil.z).map(|(c, m)| c.max(m - raw.d)).collect(), ..raw };
    let s = t.stepover * t.diameter;
    let tol = p.tolerance.max(1e-4);
    let mut passes = Vec::new();
    let dirs: &[bool] = match p.direction {
        RasterDir::X => &[false],
        RasterDir::Y => &[true],
        RasterDir::Xy => &[false, true],
    };
    for &along_y in dirs {
        let pts = simplify(&raster(&zc, s, along_y), tol);
        passes.push(Pass { moves: pts.into_iter().map(|to| Move { to, rapid: false }).collect() });
    }
    Ok(Operation { name: "3D Finishing".into(), tool: t.clone(), passes, dwell_s: 0.0 })
}

// ---------------------------------------------------------------- roughing ----

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct RoughParams {
    /// Usually an end mill; `tool.pass_depth` is the step-down and
    /// `tool.stepover` the step-over as a fraction of its diameter.
    pub tool: Tool,
    /// Material left over the surface for finishing, mm.
    pub allowance: f64,
    pub ramp_angle_deg: f64,
    #[serde(flatten)]
    pub source: ReliefSource,
    /// A grayscale image as the model, instead of a body.
    pub image: Option<crate::image::ImageRelief>,
}

impl Default for RoughParams {
    fn default() -> Self {
        RoughParams {
            tool: Tool { kind: ToolKind::EndMill, diameter: 3.175, stepover: 0.4, pass_depth: 1.0, ..Tool::default() },
            allowance: 0.3,
            ramp_angle_deg: 3.0,
            source: ReliefSource::default(),
            image: None,
        }
    }
}

/// Closed loops (first point not repeated) around where `f <= 0` on the
/// grid, inside on the left: outer boundaries counter-clockwise, holes
/// clockwise. Points off the grid count as outside.
pub fn contours(g: &Heightmap, f: impl Fn(usize, usize) -> f64) -> Vec<Vec<P2>> {
    use std::collections::HashMap;
    let (nx, ny) = (g.nx as i64, g.ny as i64);
    // Corner values on the grid padded by one point all round (outside: big).
    let val = |i: i64, j: i64| -> f64 {
        if i < 0 || j < 0 || i >= nx || j >= ny {
            1e6
        } else {
            let v = f(i as usize, j as usize);
            // Exactly zero counts as inside; keep crossings off the corners.
            if v <= 0.0 { v.min(-1e-9) } else { v }
        }
    };
    let pos = |i: i64, j: i64| [g.x0 + i as f64 * g.d, g.y0 + j as f64 * g.d];
    // An edge: (i, j, horizontal) from corner (i, j) to (i+1, j) or (i, j+1).
    type E = (i64, i64, bool);
    let cross = |e: E| -> P2 {
        let (i, j, hz) = e;
        let (i2, j2) = if hz { (i + 1, j) } else { (i, j + 1) };
        let (a, b) = (val(i, j), val(i2, j2));
        let t = a / (a - b);
        let (p, q) = (pos(i, j), pos(i2, j2));
        [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
    };
    let mut next: HashMap<E, E> = HashMap::new();
    for j in -1..ny {
        for i in -1..nx {
            let c = [val(i, j), val(i + 1, j), val(i + 1, j + 1), val(i, j + 1)];
            let inside = c.map(|v| v < 0.0);
            let n_in = inside.iter().filter(|&&b| b).count();
            if n_in == 0 || n_in == 4 {
                continue;
            }
            // Edges counter-clockwise: bottom, right, top, left; edge k runs
            // from corner k to corner k+1.
            let edges: [E; 4] = [(i, j, true), (i + 1, j, false), (i, j + 1, true), (i, j, false)];
            let exits: Vec<usize> = (0..4).filter(|&k| inside[k] && !inside[(k + 1) % 4]).collect();
            let entries: Vec<usize> = (0..4).filter(|&k| !inside[k] && inside[(k + 1) % 4]).collect();
            let saddle_joined = exits.len() == 2 && (c.iter().sum::<f64>() / 4.0) < 0.0;
            for &x in &exits {
                // Pair with the entry before it (corner cut off), or after it
                // when a saddle's middle is inside (the two corners joined).
                let pick = (1..4)
                    .map(|s| if saddle_joined { (x + s) % 4 } else { (x + 4 - s) % 4 })
                    .find(|k| entries.contains(k));
                // A cell always has as many entries as exits; skip rather than crash if not.
                let Some(pick) = pick else { continue };
                next.insert(edges[x], edges[pick]);
            }
        }
    }
    let mut loops = Vec::new();
    let mut keys: Vec<E> = next.keys().copied().collect();
    keys.sort();
    let mut used = std::collections::HashSet::new();
    for start in keys {
        if used.contains(&start) {
            continue;
        }
        let mut pts = Vec::new();
        let mut e = start;
        loop {
            used.insert(e);
            pts.push(cross(e));
            match next.get(&e) {
                Some(&n) if n != start && !used.contains(&n) => e = n,
                _ => break,
            }
        }
        pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
        if pts.len() >= 3 {
            loops.push(pts);
        }
    }
    loops
}

pub fn signed_area(l: &[P2]) -> f64 {
    let n = l.len();
    (0..n).map(|i| l[i][0] * l[(i + 1) % n][1] - l[(i + 1) % n][0] * l[i][1]).sum::<f64>() / 2.0
}

/// Simplify a closed loop, keeping it within `tol`.
fn simplify_loop(l: &[P2], tol: f64) -> Vec<P2> {
    if l.len() < 8 {
        return l.to_vec();
    }
    // Split at the point farthest from the first so both halves are open runs.
    let far = (0..l.len()).max_by(|&a, &b| {
        let da = (l[a][0] - l[0][0]).hypot(l[a][1] - l[0][1]);
        let db = (l[b][0] - l[0][0]).hypot(l[b][1] - l[0][1]);
        da.total_cmp(&db)
    }).unwrap_or(0);
    let as3 = |s: &[P2]| s.iter().map(|p| [p[0], p[1], 0.0]).collect::<Vec<_>>();
    let mut first: Vec<P2> = l[..=far].to_vec();
    let mut second: Vec<P2> = l[far..].to_vec();
    second.push(l[0]);
    first = simplify(&as3(&first), tol).iter().map(|p| [p[0], p[1]]).collect();
    second = simplify(&as3(&second), tol).iter().map(|p| [p[0], p[1]]).collect();
    first.pop();
    second.pop();
    first.extend(second);
    first
}

/// Regions (outer, holes) where the compensated map is at or below `level`.
pub fn level_regions(zc: &Heightmap, level: f64, tol: f64) -> Vec<(Vec<P2>, Vec<Vec<P2>>)> {
    let loops: Vec<Vec<P2>> = contours(zc, |i, j| zc.z[j * zc.nx + i] - level)
        .into_iter()
        .map(|l| simplify_loop(&l, tol))
        .filter(|l| l.len() >= 3 && signed_area(l).abs() > 1e-9)
        .collect();
    let (outers, holes): (Vec<Vec<P2>>, Vec<Vec<P2>>) = loops.into_iter().partition(|l| signed_area(l) > 0.0);
    let mut regions: Vec<(Vec<P2>, Vec<Vec<P2>>)> = outers.into_iter().map(|o| (o, Vec::new())).collect();
    for h in holes {
        let owner = regions
            .iter()
            .enumerate()
            .filter(|(_, (o, _))| point_in_loop(h[0], o))
            .min_by(|a, b| signed_area(&a.1.0).total_cmp(&signed_area(&b.1.0)))
            .map(|(k, _)| k);
        if let Some(k) = owner {
            regions[k].1.push(h);
        }
    }
    regions
}

/// Can the tool feed straight from a to b at `level` without cutting below
/// the compensated surface?
fn link_clear(zc: &Heightmap, a: P2, b: P2, level: f64) -> bool {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    let n = (len / (zc.d * 0.5)).ceil().max(1.0) as usize;
    (0..=n).all(|k| {
        let t = k as f64 / n as f64;
        let (x, y) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
        x >= zc.x0 - 1e-9 && y >= zc.y0 - 1e-9 && x <= zc.x_max() + 1e-9 && y <= zc.y_max() + 1e-9 && zc.sample_max(x, y) <= level + 1e-6
    })
}

/// Rotate a ring so it starts at the point nearest `p`.
fn start_near(ring: &[P2], p: P2) -> Vec<P2> {
    let k = (0..ring.len())
        .min_by(|&a, &b| {
            let da = (ring[a][0] - p[0]).hypot(ring[a][1] - p[1]);
            let db = (ring[b][0] - p[0]).hypot(ring[b][1] - p[1]);
            da.total_cmp(&db)
        })
        .unwrap_or(0);
    ring[k..].iter().chain(ring[..k].iter()).copied().collect()
}

pub fn roughing(hm: &Heightmap, p: &RoughParams) -> Result<Operation, Error> {
    let t = &p.tool;
    if !(t.diameter > 0.0) {
        return err("tool diameter must be above 0");
    }
    if !(t.stepover > 0.0 && t.stepover <= 1.0) {
        return err("stepover must be a fraction of the diameter, above 0 and at most 1");
    }
    if !(t.pass_depth > 0.0) {
        return err("stepdown (pass depth) must be above 0");
    }
    if p.allowance < 0.0 {
        return err("allowance can't be negative");
    }
    let zc = hm.compensate(t, p.allowance).dilated();
    let lowest = zc.lowest();
    if lowest > -1e-6 {
        return err("nothing to rough: with this allowance the model doesn't reach below the stock top");
    }
    let r = t.radius();
    let so = t.stepover * t.diameter;
    let tol = 0.005;
    let mut passes: Vec<Pass> = Vec::new();
    let mut prev = 0.0;
    for depth in pass_depths(-lowest, t.pass_depth) {
        let level = -depth;
        for (outer, holes) in level_regions(&zc, level, tol) {
            let rings = concentric_loops(&outer, &holes, -r, r, so, 0.1);
            let mut current: Option<Pass> = None;
            for ring in rings {
                let at: Option<P2> = current.as_ref().and_then(|c| c.moves.last()).map(|m| [m.to[0], m.to[1]]);
                let ring = match at {
                    Some(q) => start_near(&ring, q),
                    None => ring,
                };
                match (&mut current, at) {
                    (Some(c), Some(q)) if link_clear(&zc, q, ring[0], level) => {
                        for &pt in ring.iter().chain(std::iter::once(&ring[0])) {
                            c.moves.push(Move { to: [pt[0], pt[1], level], rapid: false });
                        }
                    }
                    _ => {
                        if let Some(c) = current.take() {
                            passes.push(c);
                        }
                        let pts = ramp_closed(&ring, level, prev, p.ramp_angle_deg);
                        current = Some(Pass { moves: pts.into_iter().map(|to| Move { to, rapid: false }).collect() });
                    }
                }
            }
            if let Some(c) = current.take() {
                passes.push(c);
            }
        }
        prev = level;
    }
    if passes.is_empty() {
        return err("nothing to rough: the tool fits nowhere below the stock top");
    }
    Ok(Operation { name: "3D Roughing".into(), tool: t.clone(), passes, dwell_s: 0.0 })
}

/// A lighter copy of operations for drawing: each pass simplified until the
/// whole fits in `max_points`.
pub fn thin_for_preview(ops: &[Operation], max_points: usize) -> Vec<Operation> {
    let mut tol = 0.01;
    loop {
        let thin: Vec<Operation> = ops
            .iter()
            .map(|o| Operation {
                passes: o
                    .passes
                    .iter()
                    .map(|p| {
                        let pts: Vec<[f64; 3]> = p.moves.iter().map(|m| m.to).collect();
                        Pass { moves: simplify(&pts, tol).into_iter().map(|to| Move { to, rapid: false }).collect() }
                    })
                    .collect(),
                ..o.clone()
            })
            .collect();
        let n: usize = thin.iter().flat_map(|o| o.passes.iter()).map(|p| p.moves.len()).sum();
        if n <= max_points || tol > 5.0 {
            return thin;
        }
        tol *= 2.0;
    }
}

// ------------------------------------------------------- reading the model ----

/// A body's box from an `inspect.measure` reply.
pub fn bbox_from_measure(reply: &serde_json::Value, body: &str) -> Result<([f64; 3], [f64; 3]), Error> {
    let b = reply["bodies"]
        .as_array()
        .and_then(|a| a.iter().find(|b| b["name"].as_str() == Some(body)).or_else(|| (a.len() == 1).then(|| &a[0])))
        .ok_or_else(|| Error(format!("no body called '{body}'")))?;
    let v = |k: &str| -> Option<[f64; 3]> {
        let a = b["bbox"][k].as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
    };
    match (v("min"), v("max")) {
        (Some(lo), Some(hi)) => Ok((lo, hi)),
        _ => err(format!("no box measured for '{body}'")),
    }
}

/// Rays per `view.pick` call.
pub const RAYS_PER_PICK: usize = 1024;


/// The most triangles `model.mesh` hands a plugin.
pub const MESH_BUDGET_TRIANGLES: usize = 16384;

/// A triangle mesh: vertex positions, and triangles as indices into them.
pub type Mesh = (Vec<[f64; 3]>, Vec<[usize; 3]>);

/// Read a `model.mesh` reply: positions and triangles.
pub fn parse_mesh(reply: &serde_json::Value) -> Result<Mesh, Error> {
    let pos: Vec<[f64; 3]> = reply["positions"]
        .as_array()
        .ok_or_else(|| Error("model.mesh gave no positions".into()))?
        .iter()
        .map(|p| [p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0), p[2].as_f64().unwrap_or(0.0)])
        .collect();
    let tris: Vec<[usize; 3]> = reply["triangles"]
        .as_array()
        .ok_or_else(|| Error("model.mesh gave no triangles".into()))?
        .iter()
        .map(|t| [0, 1, 2].map(|k| t[k].as_u64().unwrap_or(0) as usize))
        .collect();
    if tris.iter().any(|t| t.iter().any(|&i| i >= pos.len())) {
        return err("model.mesh: a triangle refers to a missing corner");
    }
    Ok((pos, tris))
}

/// Sample a triangle mesh from above (the highest surface at each grid
/// point), as rays straight down would.
pub fn sample_mesh(g: &GridSpec, pos: &[[f64; 3]], tris: &[[usize; 3]]) -> Vec<Option<f64>> {
    let mut s: Vec<Option<f64>> = vec![None; g.count()];
    for t in tris {
        let p = t.map(|i| pos[i]);
        let (x, y) = (p.map(|v| v[0]), p.map(|v| v[1]));
        let det = (y[1] - y[2]) * (x[0] - x[2]) + (x[2] - x[1]) * (y[0] - y[2]);
        if det.abs() < 1e-18 {
            continue; // seen edge-on from above
        }
        let lo = |v: [f64; 3]| v.iter().copied().fold(f64::MAX, f64::min);
        let hi = |v: [f64; 3]| v.iter().copied().fold(f64::MIN, f64::max);
        let i0 = ((lo(x) - g.x0) / g.d).ceil().max(0.0);
        let i1 = ((hi(x) - g.x0) / g.d).floor().min(g.nx as f64 - 1.0);
        let j0 = ((lo(y) - g.y0) / g.d).ceil().max(0.0);
        let j1 = ((hi(y) - g.y0) / g.d).floor().min(g.ny as f64 - 1.0);
        if i1 < i0 || j1 < j0 {
            continue;
        }
        let eps = 1e-9;
        for j in j0 as usize..=j1 as usize {
            let py = g.y0 + j as f64 * g.d;
            for i in i0 as usize..=i1 as usize {
                let px = g.x0 + i as f64 * g.d;
                let l0 = ((y[1] - y[2]) * (px - x[2]) + (x[2] - x[1]) * (py - y[2])) / det;
                let l1 = ((y[2] - y[0]) * (px - x[2]) + (x[0] - x[2]) * (py - y[2])) / det;
                let l2 = 1.0 - l0 - l1;
                if l0 < -eps || l1 < -eps || l2 < -eps {
                    continue;
                }
                let z = l0 * p[0][2] + l1 * p[1][2] + l2 * p[2][2];
                let c = &mut s[j * g.nx + i];
                *c = Some(c.map_or(z, |o: f64| o.max(z)));
            }
        }
    }
    s
}

/// Move a component-local mesh to world coordinates when its box differs
/// from the body's world box only by a shift. None: it was turned or scaled
/// (the caller then reads the body another way). `slack` is the mesh's chord
/// tolerance: a curved face's triangles can fall short of its exact box by that
/// much on each side, which is neither a turn nor a shift.
pub fn place_mesh(pos: &mut [[f64; 3]], world_min: [f64; 3], world_max: [f64; 3], slack: f64) -> Option<()> {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for p in pos.iter() {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let tol = 1e-3 + 1e-5 * (0..3).map(|k| world_max[k] - world_min[k]).fold(0.0, f64::max) + 2.0 * slack.max(0.0);
    for k in 0..3 {
        if ((hi[k] - lo[k]) - (world_max[k] - world_min[k])).abs() > tol {
            return None;
        }
    }
    let shift = [world_min[0] - lo[0], world_min[1] - lo[1], world_min[2] - lo[2]];
    if shift.iter().any(|s| s.abs() > tol) {
        for p in pos.iter_mut() {
            for k in 0..3 {
                p[k] += shift[k];
            }
        }
    }
    Some(())
}

/// How a model was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadBy {
    /// Its triangles, through `model.mesh` (fast, exact).
    Mesh,
    /// Rays through `view.pick` (slow for big meshes).
    Rays,
    /// A height map read by rays earlier and kept in the design.
    Cache,
}

/// About how long one ray takes through `view.pick` from a plugin on a
/// large mesh, seconds (measured: ~8 ms on a 112,000-triangle mesh).
pub const SECONDS_PER_RAY: f64 = 0.008;

/// Rays read without asking, when the resolution is automatic: about
/// two and a half minutes on a large mesh.
pub const AUTO_RAY_LIMIT: usize = 20_000;

/// Where read height maps are kept in the design's metadata.
pub const CACHE_KEY: &str = "org.carvepath.heightmaps";
/// Where the V-Carve plugin (before the Carvepath rename) kept height maps.
pub const LEGACY_CACHE_KEY: &str = "org.vcarve-plugin.heightmaps";

/// Height maps kept in the design.
pub const CACHE_ENTRIES: usize = 4;

/// The key a height map is kept under: the body, its box and size, and the grid.
pub fn cache_key(body: &str, min: [f64; 3], max: [f64; 3], faces: u64, src: &ReliefSource, g: &GridSpec) -> String {
    let r = |v: f64| (v * 1e4).round() / 1e4;
    format!(
        "{body}|{:?}|{:?}|{faces}|{}x{}@{},{},{}|s{},{},{}",
        min.map(r), max.map(r), g.nx, g.ny, r(g.x0), r(g.y0), r(g.d), src.scale, src.z_scale, src.top_offset
    )
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                out.push(B64[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut val = [255u8; 256];
    for (i, &c) in B64.iter().enumerate() {
        val[c as usize] = i as u8;
    }
    let bytes: Vec<u8> = s.bytes().filter(|&b| b != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for c in bytes.chunks(4) {
        let mut n = 0u32;
        for (k, &b) in c.iter().enumerate() {
            let v = val[b as usize];
            if v == 255 {
                return None;
            }
            n |= (v as u32) << (18 - 6 * k);
        }
        for k in 0..c.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * k)) as u8);
        }
    }
    Some(out)
}

/// A height map as JSON, its heights as 16-bit steps between the lowest and
/// highest (well under a micron apart for any relief).
pub fn encode_heightmap(hm: &Heightmap) -> serde_json::Value {
    let lo = hm.z.iter().copied().fold(f64::MAX, f64::min);
    let hi = hm.z.iter().copied().fold(f64::MIN, f64::max);
    let step = if hi > lo { (hi - lo) / 65535.0 } else { 1.0 };
    let mut bytes = Vec::with_capacity(hm.z.len() * 2);
    for z in &hm.z {
        let q = ((z - lo) / step).round().clamp(0.0, 65535.0) as u16;
        bytes.extend_from_slice(&q.to_le_bytes());
    }
    serde_json::json!({ "nx": hm.nx, "ny": hm.ny, "x0": hm.x0, "y0": hm.y0, "d": hm.d, "floor": hm.floor, "lo": lo, "step": step, "z": b64_encode(&bytes) })
}

pub fn decode_heightmap(v: &serde_json::Value) -> Option<Heightmap> {
    let n = |k: &str| v[k].as_f64();
    let (nx, ny) = (v["nx"].as_u64()? as usize, v["ny"].as_u64()? as usize);
    let bytes = b64_decode(v["z"].as_str()?)?;
    if bytes.len() != nx * ny * 2 {
        return None;
    }
    let (lo, step) = (n("lo")?, n("step")?);
    let z = bytes.chunks(2).map(|c| lo + u16::from_le_bytes([c[0], c[1]]) as f64 * step).collect();
    Some(Heightmap { nx, ny, x0: n("x0")?, y0: n("y0")?, d: n("d")?, floor: n("floor")?, z })
}

/// Metadata values keeping a height map read by rays (newest first, at most
/// CACHE_ENTRIES), for `document.metadata.set` `values`. `meta`: the
/// design's whole metadata object.
pub fn cache_with(meta: &serde_json::Value, key: &str, hm: &Heightmap) -> serde_json::Map<String, serde_json::Value> {
    // A design's properties are limited to 256 KiB in all: keep the newest map
    // only, and only when it is small (an automatic ray read is).
    crate::store::put(meta, CACHE_KEY, key, &encode_heightmap(hm).to_string(), CACHE_ENTRIES, 60_000)
}

pub fn cache_lookup(meta: &serde_json::Value, key: &str) -> Option<Heightmap> {
    let s = crate::store::get(meta, CACHE_KEY, key)?;
    decode_heightmap(&serde_json::from_str(&s).ok()?)
}

/// What reading a body produced.
pub struct ReadModel {
    pub map: Heightmap,
    /// The model's highest corner, world coordinates.
    pub top: [f64; 3],
    pub by: ReadBy,
    /// Key to keep a ray-read map under.
    pub key: String,
    /// Something the person should know (a coarsened resolution).
    pub note: Option<String>,
}

/// Read `body` into a height map: through `model.mesh` when its triangles fit
/// the plugin budget (fast, exact), else from `cached` maps, else through
/// `view.pick` rays (with an automatic resolution, coarsened to at most
/// AUTO_RAY_LIMIT rays). `cached`: the design's metadata. `run(command,
/// params)` runs an app command.
pub fn read_body(
    src: &ReliefSource,
    body: &str,
    tool_diameter: f64,
    cached: &serde_json::Value,
    mut run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<ReadModel, Error> {
    let m = run("inspect.measure", serde_json::json!({ "bodies": [body] }))?;
    let (min, max) = bbox_from_measure(&m, body)?;
    let mut g = src.grid(min, max, tool_diameter)?;
    let b = m["bodies"].as_array().and_then(|a| a.iter().find(|b| b["name"].as_str() == Some(body)).or(a.first()));
    let faces = b.and_then(|b| b["kernel"]["faces"].as_u64().or(b["faces"].as_u64())).unwrap_or(u64::MAX);
    let is_mesh = b.is_some_and(|b| b["measured_by"].as_str() == Some("mesh"));
    // Mesh bodies: their own triangles. Solids: tessellated at a tolerance
    // fine for the sampling, coarsened until it fits.
    let mut tolerances: Vec<f64> = Vec::new();
    if is_mesh {
        if faces as usize <= MESH_BUDGET_TRIANGLES {
            tolerances.push(0.05);
        }
    } else {
        let mut t = (g.d * 0.25).max(0.002);
        for _ in 0..6 {
            tolerances.push(t);
            t *= 2.0;
        }
    }
    for tol in tolerances {
        let reply = match run("model.mesh", serde_json::json!({ "body": body, "tolerance": tol })) {
            Ok(r) => r,
            Err(e) if e.0.contains("budget") || e.0.contains("exceeds") => continue,
            Err(e) => return Err(e),
        };
        let (mut pos, tris) = parse_mesh(&reply)?;
        if place_mesh(&mut pos, min, max, tol).is_none() {
            break; // turned or scaled in the design: rays see it as placed
        }
        let samples = sample_mesh(&g, &pos, &tris);
        let key = cache_key(body, min, max, faces, src, &g);
        return Ok(ReadModel { map: src.heightmap(&g, min, max, &samples)?, top: max, by: ReadBy::Mesh, key, note: None });
    }
    // Rays. An automatic resolution is coarsened to keep the wait bounded.
    let mut note = None;
    if src.resolution <= 0.0 && g.count() > AUTO_RAY_LIMIT {
        let wanted = g.d * src.scale;
        let mut res = wanted;
        while {
            let c = ReliefSource { resolution: res, ..src.clone() }.grid(min, max, tool_diameter)?;
            c.count() > AUTO_RAY_LIMIT
        } {
            res *= 1.05;
        }
        g = ReliefSource { resolution: res, ..src.clone() }.grid(min, max, tool_diameter)?;
        // Why rays: a mesh body too big to read at once, or a solid whose triangles couldn't be
        // read or placed (a solid's `faces` are its surfaces, not triangles).
        let why = if is_mesh {
            format!("has {faces} triangles, more than the {MESH_BUDGET_TRIANGLES} a plugin can read at once")
        } else {
            "couldn't be read as triangles".to_string()
        };
        let advice = if is_mesh { format!(", or use a body of at most {MESH_BUDGET_TRIANGLES} triangles") } else { String::new() };
        note = Some(format!(
            "'{body}' {why}, so it was read by rays \
             (slow: about {:.0} s per 1000). Sampled every {:.3} mm instead of {:.3} mm; set resolution to {:.3} for full detail \
             (about {:.0} minutes, once: the result is kept in the design){advice}.",
            SECONDS_PER_RAY * 1000.0,
            g.d * src.scale,
            wanted,
            wanted,
            src.grid(min, max, tool_diameter)?.count() as f64 * SECONDS_PER_RAY / 60.0
        ));
    }
    let key = cache_key(body, min, max, faces, src, &g);
    if let Some(map) = cache_lookup(cached, &key) {
        return Ok(ReadModel { map, top: max, by: ReadBy::Cache, key, note });
    }
    let above = max[2] + 1.0 + (max[2] - min[2]).abs() * 0.01;
    let mut samples = Vec::with_capacity(g.count());
    let mut k = 0;
    while k < g.count() {
        let n = RAYS_PER_PICK.min(g.count() - k);
        let rays: Vec<serde_json::Value> = (k..k + n)
            .map(|q| {
                let p = g.point(q);
                serde_json::json!({ "origin": [p[0], p[1], above], "dir": [0.0, 0.0, -1.0] })
            })
            .collect();
        let reply = run("view.pick", serde_json::json!({ "rays": rays, "all": true }))?;
        samples.extend(parse_pick(&reply, body, n)?);
        k += n;
    }
    Ok(ReadModel { map: src.heightmap(&g, min, max, &samples)?, top: max, by: ReadBy::Rays, key, note })
}
