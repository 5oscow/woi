#!/bin/bash
# woi real-drag e2e: synthetic CGEvents + real NSDraggingSource.
# usage: scripts/e2e.sh <scenario>  (convert-png|actions-copy-path|cancel-hub|outside|all)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/env.sh"
WORK="$ROOT/target.noindex/e2e/work"
BIN="$ROOT/target.noindex/e2e/woi-e2e-drag"
WOI="$ROOT/dist/woi.app/Contents/MacOS/woi"
LOG="$HOME/Library/Logs/woi/woi.log"
MARK="$WORK/log-marker"
mkdir -p "$WORK"

# rebuild harness when source is newer
if [ ! -x "$BIN" ] || [ "$ROOT/scripts/e2e/drag.swift" -nt "$BIN" ]; then
    swiftc -O "$ROOT/scripts/e2e/drag.swift" -o "$BIN"
fi

pkill -x woi 2>/dev/null || true
pkill -f woi-e2e-drag 2>/dev/null || true
sleep 0.3

fail() { echo "FAIL: $1"; tail -n 25 "$LOG" | sed 's/^/    /'; exit 1; }

assert_log() { grep -q "$1" "$MARK.new" || fail "missing log line: $1"; }
assert_nolog() { grep -q "$1" "$MARK.new" && fail "unexpected log line: $1" || true; }

run_scenario() {
    local name="$1"; shift
    echo "=== scenario: $name ==="
   local fixture="$WORK/drop-test.png"
    rm -f "$WORK"/*.jpg "$WORK"/*.png "$WORK"/*.pdf
    export WOI_FIXTURE="$fixture"
    python3 -c 'import zlib,struct
def chunk(t,d):
    import zlib,struct
    return struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d)&0xffffffff)
row=b"\x00"+b"".join(bytes((x%3*80,60,90)) for x in range(30))
open("'$fixture'","wb").write(b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",30,30,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(row*30))+chunk(b"IEND",b""))'
    : > "$MARK"
    grep -c "" "$LOG" 2>/dev/null > "$MARK.prev" || echo 0 > "$MARK.prev"
    FRONT_BEFORE=$(lsappinfo front 2>/dev/null | head -1 | sed 's/.*"//;s/".*//')
    env WOI_EXIT_AFTER_SECS=25 ${WOI_GLASS_MODE:+WOI_GLASS_MODE="$WOI_GLASS_MODE"} "$WOI" >>"$WORK/woi-stdout.log" 2>&1 &
    local woi_pid=$!
    sleep 2
    "$BIN" "$fixture" "$@" > "$WORK/harness.out" 2>&1 &
    local drag_pid=$!
    wait $drag_pid || true
    sleep 7
    kill $woi_pid 2>/dev/null || true
    tail -n +$(( $(cat "$MARK.prev") + 1 )) "$LOG" > "$MARK.new"
    local front_after=$(lsappinfo front 2>/dev/null | head -1 | sed 's/.*"//;s/".*//')
    echo "frontmost: before=${FRONT_BEFORE:-?} after=${front_after:-?}"
}

scenario="$1"
case "$scenario" in
    latency)
        echo "=== scenario: latency (5 sequential opens, one process) ==="
        f="$WORK/drop-test.png"
        rm -f "$WORK"/*.jpg "$WORK"/*.png
        python3 -c 'import zlib,struct
def chunk(t,d):
    return struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d)&0xffffffff)
row=b"\x00"+b"".join(bytes((x%3*80,60,90)) for x in range(30))
open("'$f'","wb").write(b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",30,30,8,2,0,0,0))+chunk(b"IDAT",zlib.compress(row*30))+chunk(b"IEND",b""))'
        grep -c "" "$LOG" 2>/dev/null > "$MARK.prev" || echo 0 > "$MARK.prev"
        env WOI_EXIT_AFTER_SECS=60 ${WOI_GLASS_MODE:+WOI_GLASS_MODE="$WOI_GLASS_MODE"} "$WOI" >>"$WORK/woi-stdout.log" 2>&1 &
        woi_pid=$!
        sleep 2
        for r in 1 2 3 4 5; do
            "$BIN" "$f" --mod shift --cancel hub > "$WORK/harness.out" 2>&1 || true
            sleep 1.2
        done
        kill $woi_pid 2>/dev/null || true
        tail -n +$(( $(cat "$MARK.prev") + 1 )) "$LOG" > "$MARK.new"
        grep "wheel open perf" "$MARK.new" | nl -v1
        ;;
    convert-png|all)
        run_scenario convert --mod shift --slice 0 --slices 6
        assert_log "drop received: slice=0"
        assert_log "RunConvert"
        assert_log "wheel hidden (reason=Drop)"
        assert_log "hud shown"
        ls "$WORK"/*.jpg >/dev/null 2>&1 || fail "no .jpg output in $WORK"
        echo "PASS convert-png" ;;
esac
case "$scenario" in
    actions-copy-path|all)
        run_scenario actions --mod control --slice 0 --slices 5
        assert_log "drop received: slice=0"
        assert_log "action outcome"
        PASTED=$(pbpaste)
        [ "$PASTED" = "$WORK/drop-test.png" ] || fail "pbpaste='$PASTED'"
        echo "PASS actions-copy-path" ;;
esac
case "$scenario" in
    cancel-hub|all)
        run_scenario cancel --mod shift --cancel hub
        # hub drops are rejected by the slice-only drop target -> grace path
        assert_log "wheel hidden (reason=GraceExpired)"
        assert_nolog "RunConvert"
        ls "$WORK"/*.jpg >/dev/null 2>&1 && fail "unexpected .jpg output"
        echo "PASS cancel-hub" ;;
esac
case "$scenario" in
    outside|all)
        run_scenario outside --mod shift --outside
        assert_log "wheel hidden (reason=GraceExpired)"
        assert_nolog "RunConvert"
        echo "PASS outside" ;;
esac
echo "e2e done: $scenario"
