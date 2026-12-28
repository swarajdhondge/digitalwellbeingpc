// Pulse KWin script, minimize. The helper writes this file with the app key in place of KEY_HERE (a string
// of letters, digits and the signs. _ - only), loads it, runs it once and unloads it. The key is the lower case desktop
// file name without ".desktop". The script minimizes every window of that app and calls back
//   dev.pulse.Kwin.Minimized(app_key: s, count: s)
// with the number of windows it minimized (as text). It reads the app id of each window only, no titles.
var key = "KEY_HERE";
var list = workspace.windowList !== undefined ? workspace.windowList() : workspace.clientList();
var count = 0;
for (var i = 0; i < list.length; i++) {
    var w = list[i];
    var id = String(w.desktopFileName || w.resourceClass || "");
    if (id.toLowerCase().replace(/\.desktop$/, "") !== key || !w.minimizable)
        continue;
    w.minimized = true;
    count++;
}
callDBus("dev.pulse.Kwin", "/dev/pulse/Kwin", "dev.pulse.Kwin", "Minimized", key, String(count));
