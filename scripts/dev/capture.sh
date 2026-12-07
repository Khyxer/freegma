#!/bin/sh
# Usage: capture.sh <out.png> [settle_seconds] — briefly raises Freegma above everything,
# lets it render, captures it, then minimizes it so focus returns to the user's window.
# Refuses to capture (exit 2) when Freegma didn't become the active window: KWin's focus
# stealing prevention can keep the user's window active, and `spectacle -a` would grab it.
T=$(dirname "$0")
"$T/kwin_run.sh" "$T/raise.js"
sleep "${2:-1}"
since=$(date '+%Y-%m-%d %H:%M:%S')
"$T/kwin_run.sh" "$T/active_is_freegma.js"
sleep 0.3
if ! journalctl --user --since "$since" 2>/dev/null | grep -q "FG_ACTIVE_CHECK yes"; then
    "$T/kwin_run.sh" "$T/lower.js"
    echo "capture.sh: Freegma is not the active window; not capturing" >&2
    exit 2
fi
spectacle -b -n -a -d 300 -o "$1"
"$T/kwin_run.sh" "$T/lower.js"
