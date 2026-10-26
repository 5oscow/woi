#!/bin/bash
# Converts generated fixtures through every output offered by `woi-cli formats` and reports failures with timings.
# usage: scripts/conversion-matrix.sh
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/env.sh"
CLI="$ROOT/target.noindex/release/woi-cli"
WORK="$ROOT/target.noindex/matrix"
rm -rf "$WORK"; mkdir -p "$WORK/in"
cd "$WORK/in"

python3 - <<'PY'
import zlib, struct
def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
w, h = 160, 120
rows = b"".join(b"\x00" + b"".join(bytes(((x * 255) // w, (y * 255) // h, 128, 255 if x > 20 else 0)) for x in range(w)) for y in range(h))
open("base.png", "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
open("sample.svg", "w").write('<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80" fill="#38c"/><circle cx="60" cy="40" r="25" fill="#fc3"/></svg>')
open("sample.txt", "w").write("Hello woi\nSecond line with unicode: caf\u00e9 \u2603\n")
open("sample.md", "w").write("# Title\n\nSome *emphasis* and a list:\n\n- one\n- two\n\n```\ncode\n```\n")
open("sample.html", "w").write("<html><head><title>t</title></head><body><h1>Hi</h1><p>para</p></body></html>")
open("sample.srt", "w").write("1\n00:00:01,000 --> 00:00:02,500\nHello\n\n2\n00:00:03,000 --> 00:00:04,000\nWorld\n")
open("sample.vtt", "w").write("WEBVTT\n\n00:01.000 --> 00:02.500\nHello\n\n00:03.000 --> 00:04.000\nWorld\n")
open("sample.csv", "w").write("name,qty,note\nApple,3,\"crisp, red\"\nPear,10,007\n")
import math, wave
with wave.open("base.wav", "wb") as w:
    w.setnchannels(2); w.setsampwidth(2); w.setframerate(44100)
    w.writeframes(b"".join(struct.pack("<hh", v, v) for v in (int(12000 * math.sin(i * 440 * 2 * math.pi / 44100)) for i in range(44100))))
PY
mkdir -p tree/sub && echo hello > tree/a.txt && echo world > tree/sub/b.txt
(cd tree && zip -qr ../sample.zip . && tar -cf ../sample.tar . && tar -czf ../sample.tar.gz . && tar -cJf ../sample.tar.xz . && tar -cjf ../sample.tar.bz2 . && tar --format 7zip -cf ../sample.7z .)
FFMPEG=$(command -v ffmpeg || ls /opt/homebrew/bin/ffmpeg /usr/local/bin/ffmpeg 2>/dev/null | head -1)
if [ -n "$FFMPEG" ]; then
    "$FFMPEG" -hide_banner -loglevel error -f lavfi -i testsrc2=size=320x240:rate=15 -f lavfi -i sine=f=440 -t 2 -c:v libx264 -pix_fmt yuv420p -c:a aac -shortest sample.mov
    "$FFMPEG" -hide_banner -loglevel error -i sample.mov -c copy sample.mkv
else
    echo "ffmpeg not found: video fixtures and ffmpeg-only targets skipped"
fi

run() { "$CLI" convert "$@" 2>&1; }
for ext in jpg webp heic tiff avif bmp pdf; do run base.png "$ext" --out-dir . >/dev/null; done
for ext in docx rtf doc odt; do run sample.txt "$ext" --out-dir . >/dev/null; done
run sample.csv xlsx --out-dir . >/dev/null
for ext in m4a flac aiff mp3; do run base.wav "$ext" --out-dir . >/dev/null; done

pass=0; fail=0; total_ms=0
for f in base.png base.jpg base.webp base.heic base.tiff base.avif base.bmp sample.svg base.pdf sample.txt sample.md sample.html sample.docx sample.rtf sample.doc sample.odt sample.srt sample.vtt sample.zip sample.tar sample.tar.gz sample.tar.xz sample.tar.bz2 sample.7z sample.csv sample.xlsx base.wav base.m4a base.flac base.aiff base.mp3 sample.mov sample.mkv; do
    [ -f "$f" ] || { echo "SKIP (fixture missing): $f"; continue; }
    opts=$("$CLI" formats "$f" 2>&1 | sed -n 's/.*-> //p')
    [ -n "$opts" ] || { echo "NOOPTS: $f"; continue; }
    for ext in $opts; do
        lower=$(echo "$ext" | tr 'A-Z' 'a-z')
        case "$lower" in gzip) lower="tar.gz";; esac
        out="$WORK/out/$f.$lower"; mkdir -p "$WORK/out/$f.$lower.d"
        res=$("$CLI" convert "$f" "$lower" --out-dir "$WORK/out/$f.$lower.d" 2>&1); code=$?
        ms=$(echo "$res" | sed -n 's/.* in \([0-9]*\) ms.*/\1/p')
        if [ $code -eq 0 ]; then
            produced=$(ls -A "$WORK/out/$f.$lower.d" | head -1)
            size=$(du -sk "$WORK/out/$f.$lower.d" | cut -f1)
            if [ -n "$produced" ] && [ "$size" -ge 0 ]; then pass=$((pass+1)); total_ms=$((total_ms+${ms:-0})); printf "ok   %-18s -> %-7s %5s ms\n" "$f" "$lower" "${ms:-?}"; else fail=$((fail+1)); echo "FAIL (no output) $f -> $lower"; fi
        else
            if echo "$res" | grep -q "no selectable text"; then echo "ok   $f -> $lower (expected: no selectable text)"; pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL $f -> $lower: $(echo "$res" | tail -n 1)"; fi
        fi
    done
done
echo "matrix: pass=$pass fail=$fail total_ms=$total_ms"
[ $fail -eq 0 ]
