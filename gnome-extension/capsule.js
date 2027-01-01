// The small capsule at the bottom of the screen. It never takes focus and never receives clicks.

import Atk from 'gi://Atk';
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const FADE = 200;
const MESSAGE = 2500;
const BARS = [4, 3, 2, 1, 0, 1, 2, 3, 4]; // how many steps old the level is that each bar shows

export class Capsule {
    constructor() {
        this._phase = 'idle';
        this._levels = [0, 0, 0, 0, 0];
        this._messageTimer = 0;
        this._isShown = false;

        this._bars = new St.DrawingArea({
            width: 48,
            height: 20,
            x_expand: true,
            x_align: Clutter.ActorAlign.CENTER,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._bars.connect('repaint', area => this._draw(area));
        this._language = new St.Label({style_class: 'word-flow-language', y_align: Clutter.ActorAlign.CENTER});
        this._message = new St.Label({
            y_align: Clutter.ActorAlign.CENTER,
            accessible_role: Atk.Role.NOTIFICATION,
        });
        this._box = new St.BoxLayout({style_class: 'word-flow-capsule', reactive: false, visible: false, opacity: 0});
        [this._bars, this._language, this._message].forEach(part => this._box.add_child(part));
        // Above full-screen windows and menus. Nothing in it is reactive, so clicks go to what is below.
        Main.layoutManager.addTopChrome(this._box, {affectsStruts: false, trackFullscreen: false});
        this._box.connect('notify::allocation', () => this._place());
    }

    destroy() {
        this._stopMessage();
        this._allowDirectDrawing();
        Main.layoutManager.removeChrome(this._box);
        this._box.destroy();
    }

    /** phase: 'idle', 'recording' or 'processing'. */
    setPhase(phase, language) {
        this._phase = phase;
        if (phase === 'recording') {
            this._stopMessage();
            this._levels.fill(0);
            this._language.text = language;
        }
        this._update();
    }

    showMessage(text) {
        if (this._phase === 'recording')
            return;
        this._stopMessage();
        this._message.text = text;
        this._messageTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, MESSAGE, () => {
            this._messageTimer = 0;
            this._update();
            return GLib.SOURCE_REMOVE;
        });
        this._update();
    }

    setLevel(level) {
        this._levels.unshift(Math.min(Math.max(level, 0), 1) || 0);
        this._levels.pop();
        this._bars.queue_repaint();
    }

    /** Where the capsule is, for the test report. */
    describe() {
        return {shown: this._isShown, phase: this._phase, width: this._box.width, height: this._box.height};
    }

    _stopMessage() {
        if (this._messageTimer)
            GLib.source_remove(this._messageTimer);
        this._messageTimer = 0;
    }

    _update() {
        const isMessage = this._messageTimer !== 0;
        if (!isMessage && this._phase === 'idle')
            return this._hide();
        this._message.visible = isMessage;
        this._bars.visible = !isMessage;
        this._language.visible = !isMessage && this._language.text !== '';
        this._bars.remove_all_transitions();
        this._bars.opacity = 255;
        if (!isMessage && this._phase === 'processing' && St.Settings.get().enable_animations) {
            this._bars.ease({
                opacity: 89, // 35%
                duration: 700,
                mode: Clutter.AnimationMode.EASE_IN_OUT_QUAD,
                autoReverse: true,
                repeatCount: -1,
            });
        }
        this._bars.queue_repaint();
        this._show();
    }

    _show() {
        if (this._isShown)
            return;
        this._isShown = true;
        // A full-screen window may be drawn directly to the screen, which would leave the capsule out.
        global.compositor.disable_unredirect();
        this._box.remove_all_transitions();
        this._box.show();
        this._box.get_parent()?.set_child_above_sibling(this._box, null);
        this._place();
        this._fade(255);
    }

    _hide() {
        if (!this._isShown)
            return;
        this._allowDirectDrawing();
        this._fade(0, () => this._box.hide());
    }

    _allowDirectDrawing() {
        if (this._isShown)
            global.compositor.enable_unredirect();
        this._isShown = false;
    }

    _fade(opacity, onComplete = () => {}) {
        // `ease` itself finishes at once when the system asks for reduced motion.
        this._box.ease({opacity, duration: FADE, mode: Clutter.AnimationMode.EASE_OUT_QUAD, onComplete});
    }

    /** Bottom centre of the monitor with the focused window, above the dock. */
    _place() {
        const layout = Main.layoutManager;
        const index = global.display.focus_window?.get_monitor() ?? layout.primaryIndex;
        const monitor = layout.monitors[index] ?? layout.primaryMonitor;
        if (!monitor)
            return;
        const area = monitor.inFullscreen ? monitor : layout.getWorkAreaForMonitor(monitor.index);
        const gap = 8 * St.ThemeContext.get_for_stage(global.stage).scale_factor;
        const x = Math.round(monitor.x + (monitor.width - this._box.width) / 2);
        const y = Math.round(area.y + area.height - this._box.height - gap);
        if (x !== this._box.x || y !== this._box.y)
            this._box.set_position(x, y);
    }

    _draw(area) {
        const cr = area.get_context();
        const [width, height] = area.get_surface_size();
        const scale = height / 20;
        const color = area.get_theme_node().get_foreground_color();
        cr.setSourceRGBA(color.red / 255, color.green / 255, color.blue / 255, 1);
        BARS.forEach((age, index) => {
            const isDot = this._phase !== 'recording';
            const thickness = (isDot ? 3.5 : 2.5) * scale;
            const length = isDot ? thickness : (2.5 + this._levels[age] * 17.5 * (1 - age * 0.13)) * scale;
            const x = width / 2 + (index - 4) * 5.5 * scale;
            const reach = Math.max(length - thickness, 0) / 2;
            cr.arc(x, height / 2 - reach, thickness / 2, Math.PI, 0);
            cr.arc(x, height / 2 + reach, thickness / 2, 0, Math.PI);
            cr.closePath();
            cr.fill();
        });
        cr.$dispose();
    }
}
