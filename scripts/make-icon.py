import math, sys
"""Generates the woi wheel mark: assets/woi-icon.svg (app icon) and
assets/woi-menubar.svg (menu-bar template). Usage: make-icon.py <out-dir>"""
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

# App icon, 1024 canvas: the wheel alone, at half the 824 pt icon grid
s = wheel(512, 512, 98, 206, 15)
app = f'''<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
<defs>
<linearGradient id="slice" gradientUnits="userSpaceOnUse" x1="0" y1="306" x2="0" y2="718">
<stop offset="0" stop-color="#6E64C8"/><stop offset="1" stop-color="#3A3380"/></linearGradient>
<linearGradient id="accent" gradientUnits="userSpaceOnUse" x1="0" y1="306" x2="0" y2="414">
<stop offset="0" stop-color="#C2B8FF"/><stop offset="1" stop-color="#7A69FF"/></linearGradient>
<linearGradient id="hub" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#FFFFFF"/><stop offset="1" stop-color="#E4E0FF"/></linearGradient>
</defs>
''' + "\n".join(f'<path d="{d}" fill="{"url(#accent)" if i == 0 else "url(#slice)"}"/>' for i, d in enumerate(s)) + '''
<circle cx="512" cy="512" r="75" fill="url(#hub)"/>
</svg>
'''
open(f"{out}/woi-icon.svg", "w").write(app)

# Menu-bar template: monochrome, 18 pt box
m = wheel(9, 9, 3.17, 6.5, 1.0)  # 13 pt across, centred in the 18 pt box
bar = '''<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18">
''' + "\n".join(f'<path d="{d}" fill="#000000"/>' for d in m) + '''
<circle cx="9" cy="9" r="2.0" fill="#000000"/>
</svg>
'''
open(f"{out}/woi-menubar.svg", "w").write(bar)

# Regenerate: python3 scripts/make-icon.py assets, then render woi-icon.svg to
# PNG (woi-cli convert assets/woi-icon.svg png), build an .iconset with sips
# (16-512 @1x/@2x) and `iconutil -c icns` it to assets/woi.icns.
