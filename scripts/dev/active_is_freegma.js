const w = workspace.activeWindow;
print("FG_ACTIVE_CHECK " + ((w && w.caption.indexOf("— Freegma") >= 0) ? "yes" : "no"));
