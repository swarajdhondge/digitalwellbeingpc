// Pulse add-on (GNOME Shell extension). From the probe's extension (the project notes).
// Event driven: no timer, no polling. It holds no data and keeps no file. It talks on the session bus only, which
// belongs to one user, so only the helper of the same user can reach it. The add-on is not a caller of the door.
//
//   dev.pulse.Addon  at /dev/pulse/Addon
//     signal FocusChanged(app_id: s, fullscreen: b, unix_ms: x)   on each change of the front app or its full-screen state
//     method Focused -> (app_id: s, fullscreen: b, unix_ms: x)  the same, now
//     method Minimize(app_key: s) -> ok: b                        minimize every window of that app (the key is the
//                                                                 lower case desktop file id without ".desktop")
//
// app_id is the desktop file id (for example "org.gnome.Calculator.desktop"). "none" means no app has focus.
// The add-on reads the app id and the full-screen flag only. It reads nothing else about a window.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const IFACE = `
<node>
  <interface name="dev.pulse.Addon">
    <method name="Focused">
      <arg type="s" direction="out" name="app_id"/>
      <arg type="b" direction="out" name="fullscreen"/>
      <arg type="x" direction="out" name="unix_ms"/>
    </method>
    <method name="Minimize">
      <arg type="s" direction="in" name="app_key"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <signal name="FocusChanged">
      <arg type="s" name="app_id"/>
      <arg type="b" name="fullscreen"/>
      <arg type="x" name="unix_ms"/>
    </signal>
  </interface>
</node>`;

export default class PulseAddon extends Extension {
    enable() {
        // GNOME can call enable twice when two extensions are switched on at the same moment.
        if (this._impl)
            return;
        this._tracker = Shell.WindowTracker.get_default();
        this._window = null;
        this._windowId = 0;
        this._appId = 'none';
        this._fullscreen = false;
        this._ms = Date.now();
        this._read();
        this._watchWindow();
        this._impl = Gio.DBusExportedObject.wrapJSObject(IFACE, this);
        this._impl.export(Gio.DBus.session, '/dev/pulse/Addon');
        this._nameId = Gio.bus_own_name_on_connection(
            Gio.DBus.session, 'dev.pulse.Addon', Gio.BusNameOwnerFlags.NONE, null, null);
        this._appSignal = this._tracker.connect('notify::focus-app', () => this._changed());
        this._displaySignal = global.display.connect('notify::focus-window', () => this._changed());
    }

    disable() {
        if (this._appSignal) {
            this._tracker.disconnect(this._appSignal);
            this._appSignal = 0;
        }
        if (this._displaySignal) {
            global.display.disconnect(this._displaySignal);
            this._displaySignal = 0;
        }
        this._unwatchWindow();
        if (this._nameId) {
            Gio.bus_unown_name(this._nameId);
            this._nameId = 0;
        }
        if (this._impl) {
            this._impl.unexport();
            this._impl = null;
        }
        this._tracker = null;
    }

    // Reads the front app and its full-screen flag into the fields. Returns true when one of them changed.
    _read() {
        const app = this._tracker.focus_app;
        const win = global.display.focus_window;
        let id = app ? app.get_id() : 'none';
        // An app with no desktop file gets `window:<n>`, a number that changes at every start. Send the window class, as KWin's
        // script does (`resourceClass`): it is the program's own name.
        if (id.startsWith('window:'))
            id = (win && win.get_wm_class()) || 'none';
        const fullscreen = id !== 'none' && win !== null && win.is_fullscreen();
        const changed = id !== this._appId || fullscreen !== this._fullscreen;
        this._appId = id;
        this._fullscreen = fullscreen;
        return changed;
    }

    // The full-screen flag of a window changes with no change of focus: watch the front window.
    _watchWindow() {
        const win = global.display.focus_window;
        if (win === this._window)
            return;
        this._unwatchWindow();
        if (win) {
            this._window = win;
            this._windowId = win.connect('notify::fullscreen', () => this._changed());
        }
    }

    _unwatchWindow() {
        if (this._window && this._windowId)
            this._window.disconnect(this._windowId);
        this._window = null;
        this._windowId = 0;
    }

    _changed() {
        this._watchWindow();
        if (!this._read())
            return;
        this._ms = Date.now();
        this._impl.emit_signal('FocusChanged', new GLib.Variant('(sbx)', [this._appId, this._fullscreen, this._ms]));
    }

    Focused() {
        return [this._appId, this._fullscreen, this._ms];
    }

    Minimize(appKey) {
        const wanted = appKey.toLowerCase();
        let found = false;
        for (const app of Shell.AppSystem.get_default().get_running()) {
            const id = app.get_id();
            for (const win of app.get_windows()) {
                const key = id.startsWith('window:') ? (win.get_wm_class() || '') : id.replace(/\.desktop$/, '');
                if (key.toLowerCase() !== wanted)
                    continue;
                win.minimize();
                found = true;
            }
        }
        return found;
    }
}
