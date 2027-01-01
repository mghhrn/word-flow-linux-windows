// The part of Word Flow that lives inside GNOME Shell: it inserts text, shows the capsule and says what has the focus.
// An error here could disturb the whole desktop, so every call is caught, and nothing ever blocks.

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import Shell from 'gi://Shell';

import * as Config from 'resource:///org/gnome/shell/misc/config.js';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {Capsule} from './capsule.js';
import {Focus} from './focus.js';

const APP_NAME = 'io.github.mghhrn.wordflow';
const APP_PROGRAM = '/usr/bin/word-flow';
const OWN_NAME = 'io.github.mghhrn.wordflow.Shell';
const PATH = '/io/github/mghhrn/wordflow/Shell';

const KEY_LEFTCTRL = 29;
const KEY_LEFTSHIFT = 42;
const LONGEST_RECORDING = 6 * 60 * 1000;
const RECEIPT = 300;

const INTERFACE = `
<node>
  <interface name="io.github.mghhrn.wordflow.Shell1">
    <method name="GetVersion"><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
    <method name="GetFocus"><arg type="a{sv}" direction="out"/></method>
    <method name="Insert"><arg type="s" direction="in"/><arg type="s" direction="out"/></method>
    <method name="PressPaste">
      <arg type="u" direction="in" name="key"/><arg type="b" direction="in" name="shift"/>
      <arg type="s" direction="out"/>
    </method>
    <method name="CopyText"><arg type="s" direction="in"/></method>
    <method name="ShowPhase"><arg type="s" direction="in"/><arg type="s" direction="in"/></method>
    <method name="ShowMessage"><arg type="s" direction="in"/></method>
    <method name="SetLevel"><arg type="d" direction="in"/></method>
    <method name="SetRecording"><arg type="b" direction="in"/><arg type="s" direction="in" name="modifiers"/></method>
  </interface>
</node>`;

export default class WordFlow extends Extension {
    enable() {
        try {
            this._start();
        } catch (error) {
            this.disable(); // leaves nothing half done
            throw error;
        }
    }

    _start() {
        this._focus = new Focus();
        this._capsule = new Capsule();
        this._timers = new Map(); // running timers, and what to call if they are stopped early
        this._escape = 0;
        this._trusted = null;
        this._keyboard = null;
        this._appWatch = Gio.bus_watch_name(Gio.BusType.SESSION, APP_NAME, Gio.BusNameWatcherFlags.NONE,
            null, () => this._appIsGone());
        this._service = Gio.DBusExportedObject.wrapJSObject(INTERFACE, this);
        this._service.export(Gio.DBus.session, PATH);
        this._ownName = Gio.bus_own_name_on_connection(Gio.DBus.session, OWN_NAME, Gio.BusNameOwnerFlags.NONE, null, null);
    }

    disable() {
        // Each on its own, so that a failure of one leaves nothing else behind.
        const steps = [
            () => this._ownName && Gio.bus_unown_name(this._ownName),
            () => this._appWatch && Gio.bus_unwatch_name(this._appWatch),
            () => this._service?.unexport(),
            () => this._releaseEscape(),
            () => this._timers?.forEach((stopped, id) => { GLib.source_remove(id); stopped(); }),
            () => this._capsule?.destroy(),
            () => this._focus?.destroy(),
            () => this._keyboard?.run_dispose(),
        ];
        for (const step of steps) {
            try {
                step();
            } catch (error) {
                console.error(`Word Flow: ${error.message}`);
            }
        }
        this._service = this._capsule = this._focus = this._timers = this._keyboard = this._trusted = null;
        this._ownName = this._appWatch = 0;
    }

    // What the app can call. `_handle` checks the caller first, and turns every error into an answer.

    GetVersionAsync(_, call) {
        this._handle(call, '(ss)', () => [this.metadata['version-name'] ?? '', Config.PACKAGE_VERSION]);
    }

    GetFocusAsync(_, call) {
        this._handle(call, '(a{sv})', () => {
            const focus = this._focus;
            const before = focus.textBefore;
            const about = {
                app: new GLib.Variant('s', focus.appId),
                x11: new GLib.Variant('b', focus.isX11),
                process: new GLib.Variant('i', focus.process),
                field: new GLib.Variant('b', focus.hasField),
                secure: new GLib.Variant('b', focus.isSecure),
                password: new GLib.Variant('s', focus.password),
                purpose: new GLib.Variant('i', focus.purpose),
                hints: new GLib.Variant('i', focus.hints),
                layout: new GLib.Variant('s', focus.layout),
            };
            if (before)
                about.before = new GLib.Variant('s', before.at(-1) ?? '');
            return [about];
        });
    }

    InsertAsync([text], call) {
        this._handle(call, '(s)', async () => [await this._insert(text)]);
    }

    PressPasteAsync([key, shift], call) {
        this._handle(call, '(s)', async () => [await this._pressPaste(key, shift)]);
    }

    CopyTextAsync([text], call) {
        this._handle(call, null, () => {
            const source = Meta.SelectionSourceMemory.new('text/plain;charset=utf-8', new TextEncoder().encode(text));
            global.display.get_selection().set_owner(Meta.SelectionType.SELECTION_CLIPBOARD, source);
        });
    }

    ShowPhaseAsync([phase, language], call) {
        this._handle(call, null, () => this._capsule.setPhase(phase, language));
    }

    ShowMessageAsync([text], call) {
        this._handle(call, null, () => this._capsule.showMessage(text));
    }

    SetLevelAsync([level], call) {
        this._handle(call, null, () => this._capsule.setLevel(level));
    }

    SetRecordingAsync([isRecording, modifiers], call) {
        this._handle(call, null, () => isRecording ? this._catchEscape(modifiers) : this._releaseEscape());
    }

    async _handle(call, type, work) {
        try {
            if (!await this._isApp(call.get_sender()) || !this._service)
                throw new Error('Only the installed Word Flow app may use this');
            const result = await work();
            call.return_value(type ? new GLib.Variant(type, result) : null);
        } catch (error) {
            call.return_dbus_error(`${APP_NAME}.Error`, error.message ?? 'failed');
        }
    }

    /** The caller must own the app's name on the bus and run from the installed program, which only root can replace. */
    async _isApp(sender) {
        if (this._trusted === sender)
            return true;
        const [owner] = await askBus('GetNameOwner', '(s)', [APP_NAME]);
        if (owner !== sender)
            return false;
        const [pid] = await askBus('GetConnectionUnixProcessID', '(s)', [sender]);
        if (GLib.file_read_link(`/proc/${pid}/exe`) !== APP_PROGRAM)
            return false;
        const program = Gio.File.new_for_path(APP_PROGRAM)
            .query_info('unix::uid', Gio.FileQueryInfoFlags.NOFOLLOW_SYMLINKS, null);
        if (program.get_attribute_uint32('unix::uid') !== 0)
            return false;
        this._trusted = sender; // the bus never gives the same sender name twice
        return true;
    }

    _appIsGone() {
        try {
            this._trusted = null;
            this._releaseEscape();
            this._capsule?.setPhase('idle', '');
        } catch (error) {
            console.error(`Word Flow: ${error.message}`);
        }
    }

    /** Resolves to true after the time, or to false if the extension is turned off before. */
    _wait(milliseconds) {
        return new Promise(resolve => {
            const id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, milliseconds, () => {
                this._timers?.delete(id);
                resolve(true);
                return GLib.SOURCE_REMOVE;
            });
            this._timers.set(id, () => resolve(false));
        });
    }

    async _insert(text) {
        const focus = this._focus;
        if (focus.isSecure)
            return 'secure';
        // The app already removes these. Checked again here, because a Return could send a message or run a command.
        if (!focus.hasField || text === '' || /[\p{Cc}\u2028\u2029]/u.test(text))
            return 'ignored';
        const isShared = focus.textBefore !== null;
        Main.inputMethod.commit(text);
        for (let waited = 0; isShared && waited < RECEIPT; waited += 20) {
            if (!await this._wait(20))
                break;
            if (focus.textBefore?.join('').endsWith(text))
                return 'inserted';
        }
        return 'unconfirmed';
    }

    async _pressPaste(key, shift) {
        // A modifier that is still held would become part of the shortcut.
        for (let waited = 0; this._focus.heldModifiers !== 0; waited += 10) {
            if (waited > LONGEST_RECORDING || !await this._wait(10))
                return 'ignored';
        }
        if (this._focus.isSecure)
            return 'secure';
        this._keyboard ??= global.stage.context.get_backend().get_default_seat()
            .create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
        const keys = [KEY_LEFTCTRL, ...shift ? [KEY_LEFTSHIFT] : [], key];
        const now = GLib.get_monotonic_time();
        keys.forEach(code => this._keyboard.notify_key(now, code, Clutter.KeyState.PRESSED));
        keys.reverse().forEach(code => this._keyboard.notify_key(now, code, Clutter.KeyState.RELEASED));
        return 'sent';
    }

    /** While recording, Escape only cancels the dictation. Otherwise it would also close a dialog in the app. */
    _catchEscape(modifiers) {
        this._releaseEscape();
        this._escape = global.display.grab_accelerator(`${modifiers}Escape`, Meta.KeyBindingFlags.IGNORE_AUTOREPEAT);
        if (this._escape === Meta.KeyBindingAction.NONE)
            return;
        Main.wm.allowKeybinding(Meta.external_binding_name_for_action(this._escape), Shell.ActionMode.ALL);
        this._escapeTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, LONGEST_RECORDING, () => {
            this._escapeTimer = 0;
            this._releaseEscape();
            return GLib.SOURCE_REMOVE;
        });
    }

    _releaseEscape() {
        if (this._escapeTimer)
            GLib.source_remove(this._escapeTimer);
        this._escapeTimer = 0;
        if (this._escape) {
            const action = this._escape;
            this._escape = 0;
            global.display.ungrab_accelerator(action);
            Main.wm.allowKeybinding(Meta.external_binding_name_for_action(action), Shell.ActionMode.NONE);
        }
    }
}

function askBus(method, type, values) {
    return new Promise((resolve, reject) => {
        Gio.DBus.session.call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', method,
            new GLib.Variant(type, values), null, Gio.DBusCallFlags.NONE, 1000, null, (bus, result) => {
                try {
                    resolve(bus.call_finish(result).deepUnpack());
                } catch (error) {
                    reject(error);
                }
            });
    });
}
