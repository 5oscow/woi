import math, sys
"""Generates the woi wordmark: assets/woi-icon.svg (app icon: "woi" on a
lavender tile, the o drawn as the six-slice wheel) and assets/woi-menubar.svg
(menu-bar template: the wheel o alone). Usage: make-icon.py <out-dir>"""
out = sys.argv[1]

def sector(cx, cy, r_in, r_out, a0, a1, gap):
    # annular sector between angles a0..a1 (radians, 0 = up, clockwise) with a constant-width gap
    def pt(r, a):
        return (cx + r * math.sin(a), cy - r * math.cos(a))
    go, gi = gap / 2 / r_out, gap / 2 / r_in
    p1, p2 = pt(r_out, a0 + go), pt(r_out, a1 - go)
    p3, p4 = pt(r_in, a1 - gi), pt(r_in, a0 + gi)
    f = lambda p: f"{p[0]:.2f} {p[1]:.2f}"
    return (f"M{f(p1)} A{r_out} {r_out} 0 0 1 {f(p2)} L{f(p3)} "
            f"A{r_in} {r_in} 0 0 0 {f(p4)} Z")

def wheel(cx, cy, r_in, r_out, gap, n=6):
    span = 2 * math.pi / n
    return [sector(cx, cy, r_in, r_out, i * span - span / 2, i * span + span / 2, gap) for i in range(n)]

def squircle(x, y, size, n=5.0, steps=256):
    # superellipse |x|^n + |y|^n = 1: the continuous-corner macOS tile shape
    a = size / 2
    cx, cy = x + a, y + a
    pts = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        c, s = math.cos(t), math.sin(t)
        px = cx + a * math.copysign(abs(c) ** (2 / n), c)
        py = cy + a * math.copysign(abs(s) ** (2 / n), s)
        pts.append(f"{px:.2f} {py:.2f}")
    return "M" + " L".join(pts) + " Z"

# --- App icon, 1024 canvas, 824 pt tile at 100 (Apple's icon grid) ---
INK = "#221C55"
STROKE = 46
TOP, BASE = 446, 604            # x-height band of the letters (stroke centres)
O_CX, O_CY = 0, (TOP + BASE) / 2
R_OUT = (BASE - TOP) / 2 + STROKE / 2   # the o's outer edge meets the letters' outer edges
R_IN = R_OUT - 50

# lay the three letters out on one line, then centre the group
w_pts = [(0, TOP), (55, BASE), (103, TOP + 40), (151, BASE), (206, TOP)]
w_right = 206 + STROKE / 2
o_left = w_right + 34
o_cx = o_left + R_OUT
i_x = o_cx + R_OUT + 34 + STROKE / 2
group_left, group_right = -STROKE / 2, i_x + STROKE / 2
shift = 512 - (group_left + group_right) / 2

w_path = "M" + " L".join(f"{x + shift:.2f} {y:.2f}" for x, y in w_pts)
slices = wheel(o_cx + shift, O_CY, R_IN, R_OUT, 13)
i_cx = i_x + shift
dot_cy = TOP - 70

app = f'''<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
<defs>
<linearGradient id="tile" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#F6F4FF"/><stop offset="1" stop-color="#DCD7FF"/></linearGradient>
<linearGradient id="slice" gradientUnits="userSpaceOnUse" x1="0" y1="{O_CY - R_OUT:.0f}" x2="0" y2="{O_CY + R_OUT:.0f}">
<stop offset="0" stop-color="#6A5FE0"/><stop offset="1" stop-color="#3C3390"/></linearGradient>
<linearGradient id="accent" gradientUnits="userSpaceOnUse" x1="0" y1="{O_CY - R_OUT:.0f}" x2="0" y2="{O_CY - R_IN:.0f}">
<stop offset="0" stop-color="#B9AEFF"/><stop offset="1" stop-color="#8B7CFF"/></linearGradient>
</defs>
<path d="{squircle(100, 100, 824)}" fill="url(#tile)"/>
<path d="{w_path}" fill="none" stroke="{INK}" stroke-width="{STROKE}" stroke-linecap="round" stroke-linejoin="round"/>
''' + "\n".join(f'<path d="{d}" fill="{"url(#accent)" if i == 0 else "url(#slice)"}"/>' for i, d in enumerate(slices)) + f'''
<line x1="{i_cx:.2f}" y1="{TOP + 36}" x2="{i_cx:.2f}" y2="{BASE}" stroke="{INK}" stroke-width="{STROKE}" stroke-linecap="round"/>
<circle cx="{i_cx:.2f}" cy="{dot_cy}" r="{STROKE * 0.62:.1f}" fill="{INK}"/>
</svg>
'''
open(f"{out}/woi-icon.svg", "w").write(app)

# --- Menu-bar template: the wheel o alone, monochrome, 18 pt box ---
m = wheel(9, 9, 3.6, 7.0, 1.1)
bar = '''<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18">
''' + "\n".join(f'<path d="{d}" fill="#000000"/>' for d in m) + '''
</svg>
'''
open(f"{out}/woi-menubar.svg", "w").write(bar)

# Regenerate: python3 scripts/make-icon.py assets && scripts/make-icns.sh
