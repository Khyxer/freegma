const list = workspace.windowList();
for (let i = 0; i < list.length; i++) {
    const w = list[i];
    if (w.caption.indexOf("— Freegma") >= 0) { w.keepAbove = false; w.minimized = true; }
}
