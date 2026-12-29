// KWin supplies logical coordinates, including the output's desktop offset.
let last = "";
let ticks = 0;
let acknowledged = true;
let watchedWindow = null;
function publish() {
    const w = workspace.activeWindow;
    let output = "", id = "", geometry = "";
    if (w && w.normalWindow && !w.minimized && !w.fullScreen && !workspace.showingDesktop) {
        const area = workspace.clientArea(KWin.MaximizeArea, w);
        const frame = w.frameGeometry;
        output = w.output.name;
        id = String(w.internalId);
        geometry = [frame.x - area.x, frame.y - area.y, frame.width].map(Math.round).join(",");
    }
    const key = output + ":" + id + ":" + geometry;
    if (last !== key) {
        last = key;
        callDBus("DOG_BUS", "/Dog", "org.dogcompanion.Windows", "Update", output, id, geometry, () => { acknowledged = true; });
    }
}
function windowClosed() {
    watchedWindow = null;
}

function watchWindow(window) {
    if (watchedWindow) {
        watchedWindow.frameGeometryChanged.disconnect(publish);
        watchedWindow.closed.disconnect(windowClosed);
    }
    watchedWindow = window;
    if (watchedWindow) {
        watchedWindow.frameGeometryChanged.connect(publish);
        watchedWindow.closed.connect(windowClosed);
    }
}

function watchActiveWindow() {
    watchWindow(workspace.activeWindow);
    publish();
}

const timer = new QTimer();
timer.interval = 80;
timer.timeout.connect(() => {
    // Check state changes beyond geometry and stop tracking if the pet exits.
    if (++ticks >= 40) {
        if (!acknowledged) {
            timer.stop();
            workspace.windowActivated.disconnect(watchActiveWindow);
            watchWindow(null);
            return;
        }
        ticks = 0;
        acknowledged = false;
        last = "";
    }
    publish();
});
workspace.windowActivated.connect(watchActiveWindow);
timer.start();
watchActiveWindow();
