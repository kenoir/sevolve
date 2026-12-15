#!/usr/bin/env python3
# Usage: sevolve REPO -o out.mp4 --camera-log cam.csv && python3 tools/camstats.py cam.csv [video-width]
# Camera smoothness from a --camera-log CSV. Pan is measured in screen widths, zoom in
# doublings (log2 of scale), so the numbers reflect what a viewer sees.
import csv, math, sys
rows = list(csv.DictReader(open(sys.argv[1])))
W = float(sys.argv[2]) if len(sys.argv) > 2 else 960
t = [float(r["t"]) for r in rows]; x = [float(r["x"]) for r in rows]
y = [float(r["y"]) for r in rows]; s = [float(r["scale"]) for r in rows]
dt = t[1] - t[0]
z = [math.log2(v) for v in s]
zv = [(z[i+1] - z[i]) / dt for i in range(len(z) - 1)]                      # doublings/s
pv = [math.hypot(x[i+1]-x[i], y[i+1]-y[i]) * s[i] / W / dt for i in range(len(x) - 1)]  # widths/s
za = [abs(zv[i+1] - zv[i]) / dt for i in range(len(zv) - 1)]
pa = [abs(pv[i+1] - pv[i]) / dt for i in range(len(pv) - 1)]
def pct(v, p): v = sorted(v); return v[int((len(v) - 1) * p)]
rev = sum(1 for i in range(len(zv) - 1) if zv[i] * zv[i+1] < 0 and abs(zv[i]) > 0.02)
print(f"zoom speed  p95 {pct([abs(v) for v in zv],.95):.3f} max {max(abs(v) for v in zv):.3f} doublings/s")
print(f"zoom accel  p95 {pct(za,.95):.3f} max {max(za):.3f} doublings/s^2   zoom reversals/min {rev / (t[-1] / 60):.1f}")
print(f"pan speed   p95 {pct(pv,.95):.3f} max {max(pv):.3f} widths/s")
print(f"pan accel   p95 {pct(pa,.95):.3f} max {max(pa):.3f} widths/s^2")
