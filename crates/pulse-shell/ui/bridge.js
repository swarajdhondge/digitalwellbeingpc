// The page's way to the shell: the commands and events of the forwarder. The page never talks to the door
// itself; the shell passes each call on, and drops a call that is not on the main screen list. The preview page
// (preview.html) puts a scripted bridge in this place; nothing else in the page changes.
(function (g) {
  'use strict';
  const core = g.__TAURI__.core, ev = g.__TAURI__.event;
  g.PulseBridge = {
    // A door call: resolves with the result, rejects with { name, message } (the error name of the door).
    door: (method, params) => core.invoke('door', { method, params: params === undefined ? null : params }),
    doorState: () => core.invoke('door_state'),
    texts: (tag) => core.invoke('texts', { tag: tag || '' }),
    takeTarget: () => core.invoke('take_open_target'),
    // The buttons of the window bar that the pack draws (ticket P11): `minimize`, `toggle_maximize` and `close`; also `theme_dark`, `theme_light`, `theme_auto` (the system's bar follows the theme, Linux). The shell does the work.
    windowControl: (action) => core.invoke('window_control', { action }),
    // How many physical pixels one css pixel is (`devicePixelRatio`). The shell keeps the least and the first size of the window in css pixels.
    cssScale: (scale) => core.invoke('window_control', { action: 'css_scale', scale }),
    // "Start Pulse" and "Restart Pulse" (ticket N13): the shell starts the service when nothing answers, and the helper when only it is missing.
    startPulse: () => core.invoke('start_pulse'),
    // What the shell opens for the page: a word, never a path or an address. The size is the size of the data file.
    openFolder: (which) => core.invoke('open_folder', { which }),
    openLink: (which) => core.invoke('open_link', { which }),
    dataSize: () => core.invoke('data_size'),
    // The install facts for the first screen: { program_folder, pulse2_data }.
    installInfo: () => core.invoke('install_info'),
    // Back up, restore, export: a word and the title of the dialog. The shell opens the dialog and makes the door call
    // with the path that the dialog returned. The page never names a path. Resolves { cancelled } or { cancelled, result }.
    dataAction: (action, title) => core.invoke('data_action', { action, title }),
    // Own dashboards: the ready prompt, a file picked by the shell's own dialog (the page names no path), and "show it now".
    dashboardPrompt: () => core.invoke('dashboard_prompt'),
    dashboardAdd: (title) => core.invoke('dashboard_add', { title }),
    dashboardApply: () => core.invoke('dashboard_apply'),
    // Link a dashboard: the shell downloads the file once and keeps it; the page gets the host, the size and a name, and asks
    // the person. `dashboardLinkAdd` hands the file to the service; `dashboardLinkCancel` drops it. The page never holds the file.
    dashboardLinkFetch: (url) => core.invoke('dashboard_link_fetch', { url }),
    dashboardLinkAdd: () => core.invoke('dashboard_link_add', { name: null }),
    dashboardLinkCancel: () => core.invoke('dashboard_link_cancel'),
    // The sign-in page of the paid sync: the shell opens the page of the running sign-in if it is an address of the account host.
    accountOpenPage: () => core.invoke('account_open_page'),
    onEvent: (cb) => ev.listen('door-event', (e) => cb(e.payload.method, e.payload.params)),
    onState: (cb) => ev.listen('door-state', (e) => cb(e.payload.state)),
    onTarget: (cb) => ev.listen('open-target', (e) => cb(e.payload.target))
  };
})(window);
