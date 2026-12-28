// Pulse KWin script, "front app now". A KWin script cannot answer a D-Bus call. So the helper loads this
// file, runs it once and unloads it, and the script calls back
//   dev.pulse.Kwin.Answer(app_id: s, fullscreen: b, unix_ms: s)
// with the app that is active at that moment. Same app id rules as pulse-focus.js. No window titles.
var w = workspace.activeWindow !== undefined ? workspace.activeWindow : workspace.activeClient;
var id = w ? String(w.desktopFileName || w.resourceClass || "none") : "none";
callDBus("dev.pulse.Kwin", "/dev/pulse/Kwin", "dev.pulse.Kwin", "Answer", id, id !== "none" && !!w.fullScreen, String(Date.now()));
