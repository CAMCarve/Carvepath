"""Check a relief G-code against the model height map: no gouges (tool tip
below where the tool touches the surface + allowance) and how much stock is
left after each tool (simulated on the grid)."""
import sys, re, numpy as np
hm_path, nc_path = sys.argv[1], sys.argv[2]
raw = open(hm_path, 'rb').read()
nl = raw.index(b'\n'); nx, ny, x0, y0, d = raw[:nl].split(); nx, ny = int(nx), int(ny); x0, y0, d = float(x0), float(y0), float(d)
H = np.frombuffer(raw[nl+1:], '<f4').reshape(ny, nx).astype(np.float64)
floor = H.min()
def comp(r, a, ball):
    reach = r + a; k = int(np.ceil(reach / d))
    P = np.full((ny + 2*k, nx + 2*k), floor); P[k:k+ny, k:k+nx] = H
    out = np.full_like(H, -1e9)
    for dj in range(-k, k+1):
        for di in range(-k, k+1):
            dist = d * np.hypot(di, dj)
            if dist > reach + 1e-9: continue
            lift = (np.sqrt(max(reach*reach - dist*dist, 0)) - r) if ball else (a if dist <= r else np.sqrt(max(a*a - (dist-r)**2, 0)))
            out = np.maximum(out, P[k+dj:k+dj+ny, k+di:k+di+nx] + lift)
    return out
# parse gcode into tools
tools = []; cur = None; pos = np.array([0., 0., 5.])
for line in open(nc_path):
    m = re.match(r'\( ==== tool \d+: ([\d.]+) mm (end mill|ball nose)', line)
    if m: cur = {'d': float(m.group(1)), 'ball': m.group(2) == 'ball nose', 'moves': []}; tools.append(cur); continue
    if not line.startswith(('G0', 'G1')): continue
    new = pos.copy()
    for ax, v in re.findall(r'([XYZ])(-?[\d.]+)', line): new['XYZ'.index(ax)] = float(v)
    if cur is not None: cur['moves'].append((pos.copy(), new.copy(), line.startswith('G1')))
    pos = new
if not tools:
    sys.exit("no tool headers like '( ==== tool 1: 6 mm end mill' found: nothing was checked")
stock = np.zeros_like(H)  # top of material
X = x0 + np.arange(nx) * d; Y = y0 + np.arange(ny) * d
for t in tools:
    r = t['d'] / 2; zc = comp(r, 0.0, t['ball'])
    worst = 0.0; worst_at = None; rapid_low = 0
    # tool footprint offsets for material removal
    k = int(np.ceil(r / d)); offs = [(di, dj, d*np.hypot(di, dj)) for dj in range(-k, k+1) for di in range(-k, k+1) if d*np.hypot(di, dj) <= r]
    for a, b, feed in t['moves']:
        L = np.linalg.norm(b[:2] - a[:2]); n = max(1, int(np.ceil(L / (d * 0.5))))
        for s in np.linspace(0, 1, n + 1):
            p = a + (b - a) * s
            i = int(round((p[0] - x0) / d)); j = int(round((p[1] - y0) / d))
            if not feed and p[2] < 0: rapid_low += 1
            if 0 <= i < nx and 0 <= j < ny:
                g = zc[j, i] - p[2]
                if g > worst: worst, worst_at = g, p.copy()
            if p[2] < 0.5:
                for di, dj, dist in offs:
                    ii, jj = i + di, j + dj
                    if 0 <= ii < nx and 0 <= jj < ny:
                        tip = p[2] + ((r - np.sqrt(max(r*r - dist*dist, 0))) if t['ball'] else 0)
                        if tip < stock[jj, ii]: stock[jj, ii] = tip
    left = stock - H
    print(f"{t['d']} mm {'ball' if t['ball'] else 'end mill'}: deepest gouge {worst:.4f} mm at {worst_at}; rapids below Z0: {rapid_low}")
    print(f"   stock left over model: mean {left.mean():.3f}, 95% {np.percentile(left, 95):.3f}, max {left.max():.3f}; below model anywhere: {(left < -0.01).sum()} cells (min {left.min():.4f})")
