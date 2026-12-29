
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import St from 'gi://St';

import { Extension } from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export default class SkriptOverlay extends Extension {
    enable() {
        this._stopping = false;
        this._bars = [];
        this._dots = [];

        this._pill = null;
        this._ball = null;
        this._resultIcon = null;

        this._socketService = null;
        this._socketPath = null;

        this._animationId = null;
        this._monitorChangedId = null;
        this._watchdogId = null;

        this._lastHeartbeat = 0;

        this._animationState = 'hidden';
        this._stateEnteredAt = 0;
        this._darkMode = false;
        this._resultSuccess = true;

        this._audioLevel = 0;
        this._displayLevel = 0;
        this._phase = 0;
        this._lastAnimationAt = 0;
        this._overlayCenterX = 0;
        this._overlayY = 0;

        this._createOverlay();
        this._startSocketServer();

        log('[Skript] Overlay service enabled');
    }

    // ----------------------------------------
    // CREATE OVERLAY
    // ----------------------------------------

    _createOverlay() {
        this._ball = new St.Widget({
            width: 48,
            height: 48,
            reactive: false,
            can_focus: false,
            visible: false,
            opacity: 0,
            layout_manager: new Clutter.BinLayout(),
            style: `
                background-color: ${this._getThemePalette().surface};
                border: 1px solid ${this._getThemePalette().border};
                border-radius: 24px;
            `,
        });

        this._resultIcon = new St.Label({
            text: '',
            visible: false,
            opacity: 0,
            x_expand: true,
            y_expand: true,
            x_align: Clutter.ActorAlign.CENTER,
            y_align: Clutter.ActorAlign.CENTER,
            style: `
                color: ${this._getThemePalette().text};
                font-size: 23px;
                font-weight: 500;
                text-align: center;
            `,
        });

        this._ball.add_child(this._resultIcon);

        this._pill = new St.Widget({
            width: 156,
            height: 48,
            reactive: false,
            can_focus: false,
            visible: false,
            opacity: 0,
            layout_manager: new Clutter.FixedLayout(),
            style: `
                background-color: ${this._getThemePalette().surface};
                border: 1px solid ${this._getThemePalette().border};
                border-radius: 24px;
            `,
        });

        // Microphone waveform bars.
        for (let i = 0; i < 9; i++) {
            const bar = new St.Widget({
                width: 3,
                height: 5,
                opacity: 0,
                style: `
                    background-color: ${['#2fd5f0', '#37c8f1', '#4bb0f4', '#668ef8', '#8b6cf5', '#a66aff'][i % 6]};
                    border-radius: 2px;
                `,
            });

            bar.set_position(44 + i * 8, 21);

            this._pill.add_child(bar);
            this._bars.push(bar);
        }

        // Processing dots.
        for (let i = 0; i < 3; i++) {
            const dot = new St.Widget({
                width: 6,
                height: 6,
                opacity: 0,
                style: `
                    background-color: #6f80ff;
                    border-radius: 3px;
                `,
            });

            dot.set_position(69 + i * 9, 21);

            this._pill.add_child(dot);
            this._dots.push(dot);
        }

        Main.layoutManager.addChrome(this._ball, {
            affectsStruts: false,
            trackFullscreen: true,
        });

        Main.layoutManager.addChrome(this._pill, {
            affectsStruts: false,
            trackFullscreen: true,
        });

        this._positionOverlay();

        this._monitorChangedId = Main.layoutManager.connect(
            'monitors-changed',
            () => {
                if (!this._stopping)
                    this._positionOverlay();
            }
        );

    }

    _getThemePalette() {
        if (this._darkMode) {
            return {
                surface: '#141b34',
                border: '#2f3a70',
                text: '#f1f4ff',
            };
        }
        return {
            surface: '#faf9ff',
            border: '#d6d9f3',
            text: '#26305b',
        };
    }

    _applyTheme() {
        const palette = this._getThemePalette();

        for (const widget of [this._ball, this._pill]) {
            if (!widget)
                continue;
            widget.style = `
                background-color: ${palette.surface};
                border: 1px solid ${palette.border};
                border-radius: 24px;
            `;
        }

        if (this._resultIcon) {
            this._resultIcon.style = `
                color: ${palette.text};
                font-size: 23px;
                font-weight: 500;
                text-align: center;
            `;
        }
    }

    // ----------------------------------------
    // POSITION
    // ----------------------------------------

    _positionOverlay() {
        if (this._stopping || !this._pill || !this._ball)
            return;

        const monitor = Main.layoutManager.primaryMonitor;

        if (!monitor)
            return;

        this._overlayCenterX = Math.round(
            monitor.x + monitor.width / 2
        );
        this._overlayY = Math.round(
            monitor.y + monitor.height - 48 - 24
        );

        if (this._animationState === 'hidden') {
            this._pill.set_position(this._overlayCenterX - 78, this._overlayY);
            this._ball.set_position(this._overlayCenterX - 24, this._overlayY);
        }
    }

    // ----------------------------------------
    // ANIMATION LOOP
    // ----------------------------------------

    _easeOutCubic(t) {
        t = Math.max(0, Math.min(1, t));
        return 1 - Math.pow(1 - t, 3);
    }

    _easeInCubic(t) {
        t = Math.max(0, Math.min(1, t));
        return t * t * t;
    }

    _easeInOutCubic(t) {
        t = Math.max(0, Math.min(1, t));
        return t < 0.5
            ? 4 * t * t * t
            : 1 - Math.pow(-2 * t + 2, 3) / 2;
    }

    _enterState(state) {
        this._animationState = state;
        this._stateEnteredAt = GLib.get_monotonic_time();

        if (state !== 'hidden') {
            this._startAnimation();
            this._startWatchdog();
        }
    }

    _startAnimation() {
        if (this._animationId !== null || this._stopping)
            return;

        this._lastAnimationAt = 0;
        this._animationId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            16,
            () => {
                if (this._stopping || !this._pill) {
                    this._animationId = null;
                    return GLib.SOURCE_REMOVE;
                }

                this._animate();

                if (this._animationState === 'hidden') {
                    this._animationId = null;
                    this._stopWatchdog();
                    return GLib.SOURCE_REMOVE;
                }

                return GLib.SOURCE_CONTINUE;
            }
        );
    }

    _stopAnimation() {
        if (this._animationId !== null) {
            GLib.Source.remove(this._animationId);
            this._animationId = null;
        }
        this._lastAnimationAt = 0;
    }

    _animate() {
        const now = GLib.get_monotonic_time();
        const elapsedSinceFrame = this._lastAnimationAt === 0
            ? 16
            : Math.max(0, Math.min(100, (now - this._lastAnimationAt) / 1000));
        this._lastAnimationAt = now;

        // Keep motion speed independent of the refresh interval.
        this._phase += elapsedSinceFrame * (0.075 / 40);

        this._advanceState(now);
        this._render(now, elapsedSinceFrame);
    }

    _advanceState(now) {
        for (let guard = 0; guard < 6; guard++) {
            const elapsedMs = (now - this._stateEnteredAt) / 1000;

            if (this._animationState === 'rising' && elapsedMs >= 440) {
                this._animationState = 'expanding';
                this._stateEnteredAt += 440_000;
                continue;
            }

            if (this._animationState === 'expanding' && elapsedMs >= 500) {
                this._animationState = 'visible';
                this._stateEnteredAt += 500_000;
                continue;
            }

            if (this._animationState === 'result' && elapsedMs >= 1170) {
                this._animationState = 'falling';
                this._stateEnteredAt += 1_170_000;
                continue;
            }

            if (this._animationState === 'falling' && elapsedMs >= 480) {
                this._animationState = 'hidden';
                this._stateEnteredAt = now;
            }

            break;
        }
    }

    _render(now, elapsedSinceFrame) {
        if (!this._pill || !this._ball || !this._resultIcon)
            return;

        const state = this._animationState;
        const elapsed = Math.max(
            0,
            (now - this._stateEnteredAt) / 1000
        );

        if (state === 'hidden') {
            this._pill.visible = false;
            this._ball.visible = false;
            this._resultIcon.visible = false;
            this._pill.opacity = 0;
            this._ball.opacity = 0;
            this._resultIcon.opacity = 0;
            this._pill.translation_y = 0;
            this._ball.translation_y = 0;
            for (const bar of this._bars)
                bar.opacity = 0;
            for (const dot of this._dots) {
                dot.opacity = 0;
                dot.scale_x = 1;
                dot.scale_y = 1;
            }
            return;
        }

        const centerX = this._overlayCenterX;
        const y = this._overlayY;

        if (state === 'rising') {
            const t = this._easeOutCubic(elapsed / 440);

            this._pill.visible = false;
            this._resultIcon.visible = false;
            this._resultIcon.opacity = 0;
            this._ball.visible = true;
            this._ball.opacity = 255;
            this._ball.set_position(centerX - 24, y);
            this._ball.translation_y = 65 * (1 - t);
        } else if (state === 'expanding') {
            const expandT = this._easeOutCubic(elapsed / 500);
            const width = 48 + 108 * expandT;
            const fadeT = Math.min(1, elapsed / 220);

            this._ball.visible = elapsed < 220;
            this._ball.opacity = Math.round(255 * (1 - fadeT));
            this._ball.translation_y = 0;
            this._pill.visible = true;
            this._pill.opacity = 255;
            this._pill.width = width;
            this._pill.translation_y = 0;
            this._pill.set_position(centerX - width / 2, y);
            this._resultIcon.visible = false;
            this._resultIcon.opacity = 0;
        } else if (state === 'visible') {
            this._pill.visible = true;
            this._pill.opacity = 255;
            this._pill.width = 156;
            this._pill.translation_y = 0;
            this._pill.set_position(centerX - 78, y);
            this._ball.visible = false;
            this._ball.opacity = 0;
            this._resultIcon.visible = false;
            this._resultIcon.opacity = 0;

            const opacity = Math.round(
                255 * Math.min(1, elapsed / 280)
            );
            this._animateWaveform(elapsedSinceFrame);
            for (const bar of this._bars)
                bar.opacity = opacity;
        } else if (state === 'processing') {
            this._pill.visible = true;
            this._pill.opacity = 255;
            this._pill.width = 156;
            this._pill.translation_y = 0;
            this._pill.set_position(centerX - 78, y);
            this._ball.visible = false;
            this._ball.opacity = 0;
            this._resultIcon.visible = false;
            this._resultIcon.opacity = 0;
            for (const bar of this._bars)
                bar.opacity = 0;
            this._animateDots();
        } else if (state === 'result') {
            this._ball.set_position(centerX - 24, y);
            this._ball.translation_y = 0;

            if (elapsed < 420) {
                const t = this._easeInOutCubic(elapsed / 420);
                const width = 48 + 108 * (1 - t);

                this._pill.visible = true;
                this._pill.opacity = 255;
                this._pill.width = width;
                this._pill.translation_y = 0;
                this._pill.set_position(centerX - width / 2, y);
                this._ball.visible = false;
                this._resultIcon.visible = false;
                this._resultIcon.opacity = 0;
            } else {
                const iconT = this._easeInOutCubic((elapsed - 420) / 250);

                this._pill.visible = false;
                this._pill.opacity = 0;
                this._ball.visible = true;
                this._ball.opacity = 255;
                this._resultIcon.visible = true;
                this._resultIcon.text = this._resultSuccess ? '✓' : '×';
                this._resultIcon.opacity = Math.round(255 * iconT);
            }

            for (const bar of this._bars)
                bar.opacity = 0;
            for (const dot of this._dots) {
                dot.opacity = 0;
                dot.scale_x = 1;
                dot.scale_y = 1;
            }
        } else if (state === 'falling') {
            const t = this._easeInCubic(elapsed / 480);

            this._pill.visible = false;
            this._pill.opacity = 0;
            this._resultIcon.visible = true;
            this._resultIcon.opacity = 255;
            this._ball.visible = true;
            this._ball.set_position(centerX - 24, y);
            this._ball.translation_y = 65 * t;
            this._ball.opacity = Math.round(255 * (1 - t));
            for (const bar of this._bars)
                bar.opacity = 0;
            for (const dot of this._dots) {
                dot.opacity = 0;
                dot.scale_x = 1;
                dot.scale_y = 1;
            }
        }
    }

    // ----------------------------------------
    // LIVE MICROPHONE WAVEFORM
    // ----------------------------------------

    _animateWaveform(elapsedSinceFrame) {
        const smoothing = 1 - Math.exp(-elapsedSinceFrame / 144);
        this._displayLevel +=
            (this._audioLevel - this._displayLevel) * smoothing;

        const level = Math.min(
            1,
            this._displayLevel * 5.5
        );

        for (let i = 0; i < this._bars.length; i++) {
            const centreWeight =
                0.55 + 0.45 * (1 - Math.abs(i - 4) / 4);

            const variation =
                0.82 + 0.18 * Math.abs(
                    Math.sin(this._phase + i * 0.7)
                );

            const height = Math.round(
                3 + level * 31 * centreWeight * variation
            );

            const bar = this._bars[i];

            bar.set_size(3, height);
            bar.set_position(
                44 + i * 8,
                (48 - height) / 2
            );
        }
    }

    // ----------------------------------------
    // PROCESSING DOTS
    // ----------------------------------------

    _animateDots() {
        for (let i = 0; i < this._dots.length; i++) {
            const pulse = (
                Math.sin(this._phase * 1.15 - i * 0.85) + 1
            ) / 2;

            const opacity = Math.round(145 + pulse * 85);
            const scale = 0.90 + pulse * 0.16;

            const dot = this._dots[i];

            dot.opacity = opacity;
            dot.scale_x = scale;
            dot.scale_y = scale;
        }
    }

    _showProcessing() {
        if (!this._pill || !this._ball || this._stopping)
            return;

        if (
            this._animationState === 'hidden' ||
            this._animationState === 'falling'
        )
            return;

        this._enterState('processing');

        for (const bar of this._bars)
            bar.opacity = 0;

        for (const dot of this._dots) {
            dot.opacity = 0;
            dot.scale_x = 0.8;
            dot.scale_y = 0.8;
        }
    }

    // ----------------------------------------
    // SHOW: BALL RISES, THEN EXPANDS
    // ----------------------------------------

    _showOverlay() {
        if (!this._pill || !this._ball || this._stopping)
            return;

        if (
            this._animationState === 'rising' ||
            this._animationState === 'expanding' ||
            this._animationState === 'visible'
        )
            return;

        this._audioLevel = 0;
        this._displayLevel = 0;

        this._resultIcon.visible = false;
        this._resultIcon.opacity = 0;

        for (const dot of this._dots) {
            dot.opacity = 0;
            dot.scale_x = 1;
            dot.scale_y = 1;
        }

        for (const bar of this._bars)
            bar.opacity = 0;

        this._pill.visible = false;
        this._pill.opacity = 0;
        this._ball.visible = true;
        this._ball.opacity = 255;
        this._ball.translation_y = 65;

        this._enterState('rising');
    }

    // ----------------------------------------
    // SUCCESS / ERROR RESULT
    // ----------------------------------------

    _showResult(success) {
        if (!this._pill || !this._ball || this._stopping)
            return;

        if (
            this._animationState === 'hidden' ||
            this._animationState === 'falling'
        )
            return;

        if (this._animationState !== 'processing')
            this._showProcessing();

        this._resultSuccess = !!success;

        for (const dot of this._dots)
            dot.opacity = 0;

        for (const bar of this._bars)
            bar.opacity = 0;

        this._enterState('result');
    }

    // ----------------------------------------
    // HEARTBEAT WATCHDOG
    // ----------------------------------------

    _startWatchdog() {
        if (this._watchdogId !== null || this._stopping)
            return;

        this._lastHeartbeat = GLib.get_monotonic_time();
        this._watchdogId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            1000,
            () => {
                if (this._stopping) {
                    this._watchdogId = null;
                    return GLib.SOURCE_REMOVE;
                }

                if (this._animationState === 'hidden') {
                    this._watchdogId = null;
                    return GLib.SOURCE_REMOVE;
                }

                if (this._lastHeartbeat === 0)
                    return GLib.SOURCE_CONTINUE;

                const elapsed =
                    GLib.get_monotonic_time() - this._lastHeartbeat;

                if (elapsed > 4_000_000) {
                    log('[Skript] Heartbeat lost. Hiding stale overlay.');

                    this._lastHeartbeat = 0;
                    this._hideImmediately();
                    this._watchdogId = null;
                    return GLib.SOURCE_REMOVE;
                }

                return GLib.SOURCE_CONTINUE;
            }
        );
    }

    _stopWatchdog() {
        if (this._watchdogId !== null) {
            GLib.Source.remove(this._watchdogId);
            this._watchdogId = null;
        }
        this._lastHeartbeat = 0;
    }

    // ----------------------------------------
    // UNIX SOCKET SERVER
    // ----------------------------------------

    _startSocketServer() {
        try {
            const runtimeDir = GLib.getenv('XDG_RUNTIME_DIR');

            if (!runtimeDir)
                throw new Error('XDG_RUNTIME_DIR unavailable');

            this._socketPath = GLib.build_filenamev([
                runtimeDir,
                'skript-overlay.sock',
            ]);

            try {
                GLib.unlink(this._socketPath);
            } catch (_) {
                // No stale socket.
            }

            this._socketService = Gio.SocketService.new();

            const address = Gio.UnixSocketAddress.new(
                this._socketPath
            );

            this._socketService.add_address(
                address,
                Gio.SocketType.STREAM,
                Gio.SocketProtocol.DEFAULT,
                null
            );

            this._socketService.connect(
                'incoming',
                (_service, connection) => {
                    this._handleConnection(connection);
                    return true;
                }
            );

            this._socketService.start();

            log(`[Skript] Listening on ${this._socketPath}`);

        } catch (error) {
            logError(error, '[Skript] Socket startup failed');

            if (this._socketService) {
                this._socketService.stop();
                this._socketService.close();
                this._socketService = null;
            }
        }
    }

    // ----------------------------------------
    // RECEIVE RUST COMMANDS
    // ----------------------------------------

    _handleConnection(connection) {
        const input = Gio.DataInputStream.new(
            connection.get_input_stream()
        );

        // Keep this connection open and read newline-delimited commands
        // until Rust closes it or the extension is disabled.
        this._readNextCommand(connection, input);
    }

    _readNextCommand(connection, input) {
        input.read_line_async(
            GLib.PRIORITY_DEFAULT,
            null,
            (stream, result) => {
                try {
                    const [line] = stream.read_line_finish(result);

                    // EOF: Rust closed the persistent connection.
                    if (line === null || this._stopping) {
                        connection.close(null);
                        return;
                    }

                    const command = new TextDecoder()
                        .decode(line)
                        .trim();

                    if (command.length > 0)
                        this._processCommand(command);

                    // Read the next command from the same connection.
                    if (!this._stopping)
                        this._readNextCommand(connection, input);
                    else
                        connection.close(null);

                } catch (error) {
                    logError(error, '[Skript] Socket read failed');

                    try {
                        connection.close(null);
                    } catch (_) {
                        // Already closed.
                    }
                }
            }
        );
    }

    _processCommand(command) {
        if (command === 'HEARTBEAT') {
            this._lastHeartbeat = GLib.get_monotonic_time();

        } else if (command === 'THEME:DARK') {
            this._darkMode = true;
            this._applyTheme();

        } else if (command === 'THEME:LIGHT') {
            this._darkMode = false;
            this._applyTheme();

        } else if (command === 'START') {
            log('[Skript] Recording started');
            this._showOverlay();

        } else if (command.startsWith('LEVEL:')) {
            const value = Number(command.slice(6));

            if (Number.isFinite(value)) {
                this._audioLevel = Math.max(
                    0,
                    Math.min(1, value)
                );
            }

        } else if (command === 'PROCESSING') {
            log('[Skript] Processing audio');
            this._showProcessing();

        } else if (command === 'SUCCESS') {
            log('[Skript] Transcription successful');
            this._showResult(true);

        } else if (command === 'ERROR') {
            log('[Skript] Transcription failed');
            this._showResult(false);

        } else if (command === 'STOP') {
            log('[Skript] Emergency stop');
            this._lastHeartbeat = 0;
            this._hideImmediately();
        }
    }

    // ----------------------------------------
    // HIDE OVERLAY IMMEDIATELY
    // ----------------------------------------

    _hideImmediately() {
        if (!this._pill || !this._ball)
            return;

        // Cancel legacy transitions if any survived and reset state.
        this._pill.remove_all_transitions();
        this._ball.remove_all_transitions();

        if (this._resultIcon)
            this._resultIcon.remove_all_transitions();

        for (const bar of this._bars)
            bar.remove_all_transitions();

        for (const dot of this._dots)
            dot.remove_all_transitions();

        this._stopAnimation();
        this._stopWatchdog();

        this._animationState = 'hidden';
        this._stateEnteredAt = GLib.get_monotonic_time();
        this._lastAnimationAt = 0;

        this._audioLevel = 0;
        this._displayLevel = 0;

        this._pill.visible = false;
        this._ball.visible = false;

        this._pill.opacity = 0;
        this._ball.opacity = 0;

        this._pill.translation_y = 0;
        this._ball.translation_y = 0;

        this._resultIcon.visible = false;
        this._resultIcon.opacity = 0;

        for (const bar of this._bars)
            bar.opacity = 0;

        for (const dot of this._dots) {
            dot.opacity = 0;
            dot.scale_x = 1;
            dot.scale_y = 1;
        }
    }

    // ----------------------------------------
    // CLEANUP
    // ----------------------------------------

    disable() {
        this._stopping = true;

        // Stop the socket server.
        if (this._socketService) {
            this._socketService.stop();
            this._socketService.close();
            this._socketService = null;
        }

        if (this._socketPath) {
            try {
                GLib.unlink(this._socketPath);
            } catch (_) {
                // Already removed.
            }
        }

        // Stop watchdog and animation loop.
        this._stopWatchdog();
        this._stopAnimation();

        // Disconnect monitor listener.
        if (this._monitorChangedId !== null) {
            Main.layoutManager.disconnect(this._monitorChangedId);
            this._monitorChangedId = null;
        }

        // Cancel all transitions.
        this._hideImmediately();

        // Destroy overlay widgets.
        for (const widget of [this._pill, this._ball]) {
            if (!widget)
                continue;

            try {
                Main.layoutManager.removeChrome(widget);
                widget.destroy();
            } catch (error) {
                logError(error, '[Skript] Cleanup failed');
            }
        }

        this._pill = null;
        this._ball = null;
        this._resultIcon = null;

        this._bars = [];
        this._dots = [];

        this._lastHeartbeat = 0;
        this._animationState = 'hidden';

        log('[Skript] Overlay service disabled');
    }
}
