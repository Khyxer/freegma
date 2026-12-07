#!/bin/sh
qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.unloadScript fgscript >/dev/null 2>&1
ID=$(qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.loadScript "$1" fgscript)
qdbus6 org.kde.KWin /Scripting/Script$ID org.kde.kwin.Script.run >/dev/null
qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.unloadScript fgscript >/dev/null 2>&1
