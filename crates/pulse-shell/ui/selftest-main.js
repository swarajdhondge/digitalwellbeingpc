// The main screen page of the self-test. The main list: session, read, change, confirm and events calls may pass; the
// calls of the helper and the admin calls may not.
(async () => {
  try {
    const info = await invoke('selftest_info');
    const calls = await invoke('selftest_calls');
    const state = await stateNow(2000);
    const sinceStart = Date.now() - info.start_epoch_ms;
    // The bar counts from the load of this page (`performance.now` is the time since the navigation began). The time from the start of the
    // process to the page load (the web view starting) is shown as INFO so that a slow start stays visible.
    const sinceLoad = Math.round(performance.now());
    const beforeLoad = sinceStart - sinceLoad;
    show({ name: 'state of the door', expect: info.expect, outcome: state, ok: state === info.expect, detail: sinceStart + ' ms after the start of the shell' });
    show({ name: 'state known within 2 s of the page load', expect: '<= 2000 ms', outcome: sinceLoad + ' ms', ok: sinceLoad <= 2000, detail: '' });
    show({ name: 'INFO: process start to page load', expect: 'none (information)', outcome: beforeLoad + ' ms', ok: true, detail: 'the web view starts in this time' });
    for (const c of calls) {
      if (c.class === 'helper' || c.class === 'admin') {
        await attempt('helper or admin call is dropped: ' + c.name, 'dropped', () => door(c.name, {}));
      }
    }
    await attempt('unknown call is dropped: files.read', 'dropped', () => door('files.read', {}));
    await attempt('an own method name is dropped: pulse.shell.exit', 'dropped', () => door('pulse.shell.exit', {}));
    if (info.expect === 'running') {
      await attempt('read call works: status.get', 'worked', () => door('status.get', {}));
      await attempt('read call works: settings.get', 'worked', () => door('settings.get', {}));
      await attempt('change call is passed on: settings.set (no field)', 'worked', () => door('settings.set', {}));
      const hello = await door('hello', { door_version: 1, client: 'tray', client_version: '9' });
      show({ name: 'hello of a page gets the hello of the forwarder (a page cannot choose its client kind)', expect: 'os_user', outcome: hello && hello.caller && hello.caller.kind, ok: !!(hello && hello.caller && hello.caller.kind === 'os_user'), detail: '' });
    } else {
      await attempt('a call that is allowed fails with not_running while the service is stopped: status.get', 'failed', () => door('status.get', {}));
    }
    await finish('main', { state, since_start_ms: sinceStart, since_load_ms: sinceLoad, start_to_load_ms: beforeLoad });
  } catch (e) {
    show({ name: 'self-test page', expect: 'no error', outcome: String(e), ok: false, detail: '' });
    await finish('main', { error: String(e) });
  }
})();
