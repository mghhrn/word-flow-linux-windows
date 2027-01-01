// Everything that is known about the focused app and field. The only place that reads private names of GNOME Shell:
// each of them may be missing in another version, and then counts as unknown.

import Clutter from 'gi://Clutter';
import IBus from 'gi://IBus';
import Shell from 'gi://Shell';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {getInputSourceManager} from 'resource:///org/gnome/shell/ui/status/keyboard.js';

const SENSITIVE = IBus.InputHints.PRIVATE | IBus.InputHints.HIDDEN_TEXT;

export class Focus {
    constructor() {
        this._textWindow = null;
        // The shell keeps the text of the last field that shared any, even after another window gets the focus.
        this._signal = Main.inputMethod.connect('surrounding-text-set', () => {
            this._textWindow = global.display.focus_window;
        });
    }

    destroy() {
        Main.inputMethod.disconnect(this._signal);
        this._textWindow = null;
    }

    get appId() {
        const window = global.display.focus_window;
        const app = window && Shell.WindowTracker.get_default().get_window_app(window);
        return app?.get_id().replace(/\.desktop$/, '') ?? '';
    }

    get isX11() {
        return global.display.focus_window?.get_client_type() === 1; // Meta.WindowClientType.X11
    }

    /** The process that owns the focused window, 0 if unknown. */
    get process() {
        return Math.max(global.display.focus_window?.get_pid() ?? 0, 0);
    }

    /** The keyboard layout, such as "us" or "us+dvorak". */
    get layout() {
        try {
            return getInputSourceManager().currentSource?.xkbId ?? '';
        } catch {
            return '';
        }
    }

    get hasField() {
        return Boolean(Main.inputMethod.currentFocus);
    }

    /** True if nothing may be recorded or inserted: a password field, the lock screen or a system dialog. */
    get isSecure() {
        return !this._isOrdinarySession || this.password === 'yes';
    }

    get _isOrdinarySession() {
        // The mode is called "ubuntu" on Ubuntu, so its name says nothing.
        const mode = Main.actionMode;
        return !Main.sessionMode.isLocked && !Main.sessionMode.isGreeter &&
            (mode & (Shell.ActionMode.SYSTEM_MODAL | Shell.ActionMode.LOCK_SCREEN |
                Shell.ActionMode.UNLOCK_SCREEN | Shell.ActionMode.LOGIN_SCREEN)) === 0;
    }

    get password() {
        if (!this.hasField)
            return 'unknown';
        const {_purpose: purpose, _hints: hints} = Main.inputMethod;
        if (purpose === IBus.InputPurpose.PASSWORD || purpose === IBus.InputPurpose.PIN || (hints & SENSITIVE) !== 0)
            return 'yes';
        return purpose === undefined ? 'unknown' : 'no';
    }

    /** For the test report: the kind of field as numbers, never its contents. */
    get purpose() {
        return Main.inputMethod._purpose ?? -1;
    }

    get hints() {
        return Main.inputMethod._hints ?? -1;
    }

    /** The text before the cursor as a list of characters, or null if the app does not share it. */
    get textBefore() {
        const {_surroundingText: text, _surroundingTextCursor: cursor, _surroundingTextAnchor: anchor} = Main.inputMethod;
        if (!this.hasField || this.isSecure || typeof text !== 'string' || !Number.isInteger(cursor))
            return null;
        if (this._textWindow !== global.display.focus_window)
            return null;
        // The position counts whole characters, not bytes or UTF-16 units (seen with Persian text and an emoji).
        return Array.from(text).slice(0, Number.isInteger(anchor) ? Math.min(cursor, anchor) : cursor);
    }

    get heldModifiers() {
        const all = Clutter.ModifierType;
        const [, , state] = global.get_pointer();
        return state & (all.SHIFT_MASK | all.CONTROL_MASK | all.MOD1_MASK | all.MOD4_MASK | all.SUPER_MASK);
    }
}
