// Pulse KWin script, from the probe's script (the project notes). Works on Plasma 5.27 and Plasma 6.
// Event driven: no timer. The helper loads it through org.kde.kwin.Scripting (nothing is installed in the user's folders)
// and owns the bus name dev.pulse.Kwin on the session bus. On each change of the active window, or of its full-screen
// state, the script calls
//   dev.pulse.Kwin.Report(app_id: s, fullscreen: b, unix_ms: s)
// app_id is the desktop file name of the window's app (for example "org.kde.kcalc"); "none" means no window is active.
// unix_ms is text because a JavaScript number can reach D-Bus as a double. The script reads the app id and the
// full-screen flag only. It reads nothing else about a window. If the helper does not run, the call fails and is ignored.
var last = null;
var watched = null;

function appId(w) {
    if (!w)
        return "none";
    var id = w.desktopFileName;
    if (!id)
        id = w.resourceClass;   // a window without a desktop file name
    return id ? String(id) : "none";
}

function report(w) {
    var id = appId(w);
    var fs = id !== "none" && !!w.fullScreen;
    var key = id + "|" + fs;
    if (key === last)
        return;
    last = key;
    callDBus("dev.pulse.Kwin", "/dev/pulse/Kwin", "dev.pulse.Kwin", "Report", id, fs, String(Date.now()));
}

function current() {
    // Plasma 6 names: activeWindow. Plasma 5.27 names: activeClient.
    return workspace.activeWindow !== undefined ? workspace.activeWindow : workspace.activeClient;
}

function onFullScreen() {
    report(current());
}

function onActivated(w) {
    if (watched && watched.fullScreenChanged) {
        try { watched.fullScreenChanged.disconnect(onFullScreen); } catch (e) { }
    }
    watched = w ? w : null;
    if (watched && watched.fullScreenChanged)
        watched.fullScreenChanged.connect(onFullScreen);
    report(w);
}

// Plasma 6 names: windowActivated. Plasma 5.27 names: clientActivated.
var sig = workspace.windowActivated !== undefined ? workspace.windowActivated : workspace.clientActivated;
sig.connect(onActivated);
onActivated(current());
