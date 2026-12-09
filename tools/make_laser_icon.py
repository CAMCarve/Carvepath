#!/usr/bin/env python3
"""Carvepath Laser's app icon: the Vitruvian Man test piece, cut from plywood, on a dark tile with
the laser's dot on its rim. Writes apps/laser/icon/AppIcon.icns (and icon_1024.png beside it).

Needs shapely and numpy (pip install shapely), and macOS's sips and iconutil.
usage: tools/make_laser_icon.py"""
import os, shutil, struct, subprocess, sys, tempfile, zlib

import numpy as np
import shapely
from shapely.affinity import scale
from shapely.geometry import LineString, Point, Polygon, box
from shapely.ops import unary_union

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "apps", "laser", "icon")


def vitruvian():
    """A stylized Vitruvian Man in a 100 mm disc, one connected lattice (mm, origin at the
    centre, y up): the circle, the square, and the man with both poses of arms and legs."""

    def limb(a, b, w0, w1, n=12):
        """A tapered limb: round-capped segments from width w0 to w1."""
        parts = []
        for i in range(n):
            t0, t1 = i / n, (i + 1) / n
            p = (a[0] + (b[0] - a[0]) * t0, a[1] + (b[1] - a[1]) * t0)
            q = (a[0] + (b[0] - a[0]) * t1, a[1] + (b[1] - a[1]) * t1)
            w = w0 + (w1 - w0) * (t0 + t1) / 2
            parts.append(LineString([p, q]).buffer(w / 2, quad_segs=12))
        return unary_union(parts)

    R_OUT, RING = 50.0, 3.5               # disc radius, ring width
    Rc = R_OUT - RING / 2                 # ring centreline: hands and feet reach it
    S = Rc / 0.608                        # Leonardo: circle radius = 0.608 x square side
    foot = -Rc                            # square base is tangent to the circle's bottom
    top = foot + S
    H = S                                 # the man's height = the square's side

    shoulder_y = foot + 0.82 * H
    hip_y = foot + 0.50 * H
    head_c = (0, top - H / 16 + 1.8)
    shapes = []
    # Head and neck.
    shapes.append(scale(Point(head_c).buffer(1, quad_segs=24), H / 21, H / 16.5))
    shapes.append(box(-2.2, shoulder_y - 1, 2.2, head_c[1] - 3))
    # Torso: shoulders, waist, hips.
    shapes.append(Polygon([(-10.5, shoulder_y + 1.2), (10.5, shoulder_y + 1.2), (11, shoulder_y - 2.5), (7.2, foot + 0.62 * H),
                           (6.6, foot + 0.56 * H), (8.2, hip_y + 1), (0, hip_y - 1.5), (-8.2, hip_y + 1), (-6.6, foot + 0.56 * H),
                           (-7.2, foot + 0.62 * H), (-11, shoulder_y - 2.5)]).buffer(0.8, quad_segs=8))
    for s in (-1, 1):
        sh = (s * 9.8, shoulder_y)
        # Arms straight out: span = height, fingertips on the square's sides.
        shapes.append(limb(sh, (s * (S / 2 - 1.2), shoulder_y), 4.6, 2.4))
        # Arms raised: fingertips on the circle, level with the top of the head.
        ry = top - 2.5
        shapes.append(limb(sh, (s * ((Rc ** 2 - ry ** 2) ** 0.5 - 1.2), ry), 4.6, 2.4))
        hip = (s * 4.6, hip_y + 0.5)
        # Legs together, feet on the square's base.
        shapes.append(limb(hip, (s * 3.2, foot + 2.4), 6.2, 3.2))
        shapes.append(limb((s * 2.6, foot + 1.3), (s * 8.5, foot + 1.3), 2.6, 2.6, 2))
        # Legs apart, feet on the circle.
        fx = 19.0
        fy = -((Rc ** 2 - fx ** 2) ** 0.5) + 2.2
        shapes.append(limb(hip, (s * fx, fy), 6.2, 3.2))
    # The square and the ring.
    half = S / 2
    sq_out = box(-half - 1.25, foot - 1.25, half + 1.25, top + 1.25)
    sq_in = box(-half + 1.25, foot + 1.25, half - 1.25, top - 1.25)
    shapes.append(sq_out.difference(sq_in))
    disc = Point(0, 0).buffer(R_OUT, quad_segs=128)
    shapes.append(disc.difference(Point(0, 0).buffer(R_OUT - RING, quad_segs=128)))
    art = unary_union(shapes)
    # Close gaps narrower than 1.6 mm (they would burn away), then keep it inside the disc.
    art = art.buffer(0.8, quad_segs=8).buffer(-0.8, quad_segs=8).intersection(disc)
    if art.geom_type != "Polygon":
        art = max(art.geoms, key=lambda g: g.area)
    # Drop specks of holes a laser can't cut cleanly.
    art = Polygon(art.exterior, [h for h in art.interiors if Polygon(h).area > 6.0]).simplify(0.03)
    return art


def png(path, rgba):
    """Write an RGBA uint8 array as a PNG."""
    h, w, _ = rgba.shape
    raw = b"".join(b"\x00" + rgba[y].tobytes() for y in range(h))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def coverage(geom, n, to_px, ss=3):
    """How much of each pixel `geom` covers (0..1), sampled ss x ss per pixel."""
    shapely.prepare(geom)
    off = (np.arange(ss) + 0.5) / ss
    xs = (np.arange(n)[:, None] + off[None, :]).ravel()
    gx, gy = np.meshgrid(xs, xs)
    x, y = to_px(gx, gy)
    inside = shapely.contains_xy(geom, x.ravel(), y.ravel()).reshape(n * ss, n * ss)
    return inside.reshape(n, ss, n, ss).mean(axis=(1, 3))


def render(n=1024):
    px = lambda v: v * n / 1024.0
    # macOS icon grid: an 824 px rounded square in the 1024 canvas.
    tile = box(px(100), px(100), px(924), px(924)).buffer(-px(185), quad_segs=32).buffer(px(185), quad_segs=32)
    ident = lambda gx, gy: (gx, gy)
    a_tile = coverage(tile, n, ident)
    # The piece: 100 mm across, 640 px, in the tile's middle; y up in mm, down in pixels.
    k, c = px(640) / 100.0, n / 2.0
    art = vitruvian()
    a_art = coverage(art, n, lambda gx, gy: ((gx - c) / k, (c - gy) / k))
    # A soft shadow under the piece.
    a_shadow = coverage(art.buffer(1.2), n, lambda gx, gy: ((gx - c - px(6)) / k, (c - gy - px(10) * -1) / k))
    yy, xx = np.mgrid[0:n, 0:n] / n
    img = np.zeros((n, n, 3))
    # The tile: a laser bed's dark slate, lighter at the top.
    top, bottom = np.array([0x2B, 0x38, 0x47]), np.array([0x12, 0x19, 0x22])
    img[:] = top * (1 - yy[..., None]) + bottom * yy[..., None]
    img *= 1 - 0.45 * a_shadow[..., None]
    # The plywood: warm, with faint grain across it.
    grain = 0.04 * np.sin(xx * 90 + 6 * np.sin(yy * 9)) + 0.03 * np.sin(xx * 23 + yy * 3)
    wood = np.array([0xE2, 0xBC, 0x8A])[None, None, :] * (1 + grain[..., None])
    img = img * (1 - a_art[..., None]) + wood * a_art[..., None]
    # The laser's dot on the rim, upper right, with its glow.
    ang = np.radians(38)
    dx, dy = c + k * 48.25 * np.cos(ang), c - k * 48.25 * np.sin(ang)
    r2 = ((np.mgrid[0:n, 0:n][1] - dx) ** 2 + (np.mgrid[0:n, 0:n][0] - dy) ** 2) / (n / 1024.0) ** 2
    glow = np.exp(-r2 / (2 * 38.0 ** 2)) * 0.85
    core = np.exp(-r2 / (2 * 7.0 ** 2))
    red = np.array([0xFF, 0x3B, 0x1F])
    img = img * (1 - glow[..., None]) + red * glow[..., None]
    img = img * (1 - core[..., None]) + np.array([255, 245, 230]) * core[..., None]
    rgba = np.zeros((n, n, 4), dtype=np.uint8)
    rgba[..., :3] = np.clip(img, 0, 255).astype(np.uint8)
    rgba[..., 3] = np.clip(a_tile * 255, 0, 255).astype(np.uint8)
    return rgba


def main():
    os.makedirs(OUT, exist_ok=True)
    master = os.path.join(OUT, "icon_1024.png")
    png(master, render(1024))
    with tempfile.TemporaryDirectory() as tmp:
        iconset = os.path.join(tmp, "AppIcon.iconset")
        os.makedirs(iconset)
        for size in (16, 32, 128, 256, 512):
            for mult in (1, 2):
                px = size * mult
                name = f"icon_{size}x{size}{'@2x' if mult == 2 else ''}.png"
                if px == 1024:
                    shutil.copy(master, os.path.join(iconset, name))
                else:
                    subprocess.run(["sips", "-z", str(px), str(px), master, "--out", os.path.join(iconset, name)], check=True, capture_output=True)
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", os.path.join(OUT, "AppIcon.icns")], check=True)
    print(os.path.join(OUT, "AppIcon.icns"))


if __name__ == "__main__":
    sys.exit(main())
