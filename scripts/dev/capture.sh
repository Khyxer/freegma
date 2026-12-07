#!/bin/sh
# Usage: capture.sh <out.png> [settle_seconds] — briefly raises Freegma above everything,
# lets it render, captures it, then minimizes it so focus returns to the user's window.
T=$(dirname "$0")
"$T/kwin_run.sh" "$T/raise.js"
spectacle -b -n -a -d $(( ${2:-1} * 1000 + 300 )) -o "$1"
"$T/kwin_run.sh" "$T/lower.js"
