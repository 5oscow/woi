#!/bin/bash
# Re-captures the README screenshots and demo into docs/media/.
#
# Takes over the screen, mouse and keyboard for about two minutes: hands off
# until it prints "done". It covers the screen with a backdrop
# (scripts/media/stage.swift), minimises open Finder windows and puts them
# back afterwards, and drives real Finder drags into the running woi (start
# woi first, with the default wheel keys). The installer shot needs
# dist/woi-<version>.dmg (scripts/make-dmg.sh). Needs ffmpeg.
#
# Positions assume the main display is 1920 x 1200 points.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/docs/media"
WORK="$(mktemp -d)"
DEMO="$WORK/Lisbon trip"
BACKDROP=""
COLLAPSED=()

restore() {
    [ -n "$BACKDROP" ] && kill "$BACKDROP" 2>/dev/null
    osascript -e 'tell application "Finder" to close (every Finder window whose name is "Lisbon trip")' 2>/dev/null || true
    for name in ${COLLAPSED[@]+"${COLLAPSED[@]}"}; do
        osascript -e "tell application \"Finder\" to set collapsed of Finder window \"$name\" to false" 2>/dev/null || true
    done
    rm -rf "$WORK"
}
trap restore EXIT

pgrep -x woi >/dev/null || { echo "start woi first" >&2; exit 1; }
mkdir -p "$OUT" "$DEMO"

swiftc -O "$ROOT/scripts/media/stage.swift" -o "$WORK/stage"
STAGE="$WORK/stage"
"$STAGE" art "$WORK/a0.png" 0
"$STAGE" art "$WORK/a1.png" 1
sips -s format heic "$WORK/a0.png" --out "$DEMO/Alfama.heic" >/dev/null
sips -s format heic "$WORK/a1.png" --out "$DEMO/Sintra.heic" >/dev/null
"$STAGE" pdf "$DEMO/Itinerary.pdf"

# clear the stage
while IFS= read -r name; do
    [ -n "$name" ] || continue
    COLLAPSED+=("$name")
    osascript -e "tell application \"Finder\" to set collapsed of Finder window \"$name\" to true"
done < <(osascript -e 'tell application "Finder" to get name of every Finder window whose collapsed is false' \
    | tr ',' '\n' | sed 's/^ *//')
"$STAGE" backdrop &
BACKDROP=$!
sleep 2

# the demo folder: three files in a bare Finder window
reset_folder() {
    find "$DEMO" -mindepth 1 -maxdepth 1 ! -name Alfama.heic ! -name Sintra.heic \
        ! -name Itinerary.pdf ! -name .DS_Store -exec rm -rf {} +
    osascript >/dev/null <<OSA
tell application "Finder"
    try
        close Finder window "Lisbon trip"
    end try
    delay 0.6
    open POSIX file "$DEMO"
    delay 0.8
    set w to Finder window "Lisbon trip"
    set current view of w to icon view
    set toolbar visible of w to false
    set statusbar visible of w to false
    set bounds of w to {300, 260, 940, 470}
    activate
end tell
OSA
    sleep 0.8
}
# icon centres in that window, in order: Alfama, Sintra, Itinerary
ALFAMA="360 348"; SINTRA="473 348"; ITINERARY="588 348"

# stills: hover a slice, shoot, let go outside the wheel (nothing runs)
SHOT=250,220,900,560
reset_folder
"$STAGE" drag $ALFAMA --pull 470,190 --mod shift --slice 0 --slices 8 --shot "$OUT/convert.png" --rect $SHOT --hold 0.4 --cancel
sleep 1.5; reset_folder
"$STAGE" drag $ITINERARY --pull 300,200 --mod command --slice 1 --slices 4 --shot "$OUT/tools.png" --rect $SHOT --hold 0.4 --cancel
sleep 1.5; reset_folder
"$STAGE" drag $SINTRA --pull 380,200 --mod control --slice 0 --slices 5 --shot "$OUT/actions.png" --rect $SHOT --hold 0.4 --cancel
sleep 1.5

# the demo: rotate the PDF, then convert a photo (in this order, so the new
# files Finder slots in never move the next file to drag)
reset_folder
"$STAGE" move 960 740
screencapture -x -v -V 16 -R 180,175,1040,650 "$WORK/demo.mov" &
RECORDER=$!
sleep 1.2
"$STAGE" drag $ITINERARY --pull 300,200 --mod command --slice 1 --slices 4 --hold 0.7
sleep 2.4
"$STAGE" drag $SINTRA --pull 380,200 --mod shift --slice 0 --slices 8 --hold 0.7
sleep 1.0
"$STAGE" move 980 760
wait $RECORDER

# the woi menu and Settings, dead centre
osascript -e 'tell application "Finder" to close Finder window "Lisbon trip"'
"$STAGE" move 1500 1000
open -b app.woi.woi
sleep 1.5
screencapture -x -R 600,364,720,472 "$OUT/menu.png"
osascript -e 'tell application "System Events" to keystroke "," using command down'
sleep 1.5
screencapture -x -R 660,250,600,700 "$OUT/settings.png"
osascript -e 'tell application "System Events" to key code 53'
sleep 0.8
open -b app.woi.woi
sleep 1
osascript -e 'tell application "System Events" to key code 53'

# the installer window
DMG="$(ls -t "$ROOT"/dist/woi-*.dmg 2>/dev/null | head -1 || true)"
if [ -n "$DMG" ] && [ ! -d /Volumes/woi ]; then
    open "$DMG"
    sleep 3
    osascript -e 'tell application "Finder" to activate'
    sleep 0.5
    screencapture -x -R 160,100,720,508 "$OUT/installer.png"
    hdiutil detach /Volumes/woi -quiet
fi

# demo.mp4 for full quality, demo.gif to play inline on GitHub
ffmpeg -v error -y -ss 0.6 -to 14.6 -i "$WORK/demo.mov" -an -c:v libx264 -preset slow \
    -crf 22 -pix_fmt yuv420p -movflags +faststart "$OUT/demo.mp4"
ffmpeg -v error -y -ss 0.6 -to 14.6 -i "$WORK/demo.mov" -vf "fps=20,scale=860:-1:flags=lanczos,\
split[a][b];[a]palettegen=max_colors=128:stats_mode=full[p];\
[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle" "$OUT/demo.gif"

echo "done: $(ls "$OUT" | tr '\n' ' ')"
