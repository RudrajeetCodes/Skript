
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
        this._resultTimeoutId = null;
        this._safetyTimeoutId = null;

        this._lastHeartbeat = 0;

        this._animationState = 'hidden';

        this._audioLevel = 0;
        this._displayLevel = 0;
        this._phase = 0;

        this._createOverlay();
        this._startSocketServer();
        this._startWatchdog();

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
                background-color: #faf9ff;
                border: 1px solid #d6d9f3;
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
                color: #26305b;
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
                background-color: #faf9ff;
                border: 1px solid #d6d9f3;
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

        this._animationId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            40,
            () => {
                if (this._stopping || !this._pill)
                    return GLib.SOURCE_REMOVE;

                this._animate();
                return GLib.SOURCE_CONTINUE;
            }
        );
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

        const centerX = Math.round(
            monitor.x + monitor.width / 2
        );

        const y = Math.round(
            monitor.y + monitor.height - 48 - 24
        );

        this._pill.set_position(centerX - 78, y);
        this._ball.set_position(centerX - 24, y);
    }

    // ----------------------------------------
    // ANIMATION LOOP
    // ----------------------------------------

    _animate() {
        this._phase += 0.075;

        if (this._animationState === 'visible') {
            this._animateWaveform();
        } else if (this._animationState === 'processing') {
            this._animateDots();
        }
    }

    // ----------------------------------------
    // LIVE MICROPHONE WAVEFORM
    // ----------------------------------------

    _animateWaveform() {
        this._displayLevel +=
            (this._audioLevel - this._displayLevel) * 0.24;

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

        if (
            this._animationState === 'rising' ||
            this._animationState === 'expanding'
        ) {
            const monitor = Main.layoutManager.primaryMonitor;

            if (!monitor)
                return;

            const centerX = Math.round(
                monitor.x + monitor.width / 2
            );

            const y = Math.round(
                monitor.y + monitor.height - 48 - 24
            );

            this._pill.remove_all_transitions();
            this._ball.remove_all_transitions();
            this._ball.visible = false;
            this._ball.opacity = 0;
            this._ball.translation_y = 0;
            this._pill.visible = true;
            this._pill.opacity = 255;
            this._pill.width = 156;
            this._pill.translation_y = 0;
            this._pill.set_position(centerX - 78, y);
        }

        this._clearSafetyTimeout();
        this._clearResultTimeout();
        this._animationState = 'processing';

        for (const bar of this._bars) {
            bar.ease({
                opacity: 0,
                duration: 240,
                mode: Clutter.AnimationMode.EASE_OUT_CUBIC,
            });
        }

        for (const dot of this._dots) {
            dot.opacity = 100;
            dot.scale_x = 0.8;
            dot.scale_y = 0.8;

            dot.ease({
                opacity: 255,
                duration: 300,
                mode: Clutter.AnimationMode.EASE_IN_OUT_CUBIC,
            });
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

        const monitor = Main.layoutManager.primaryMonitor;

        if (!monitor)
            return;

        const centerX = Math.round(
            monitor.x + monitor.width / 2
        );

        const y = Math.round(
            monitor.y + monitor.height - 48 - 24
        );

        this._clearResultTimeout();
        this._clearSafetyTimeout();
        this._pill.remove_all_transitions();
        this._ball.remove_all_transitions();
        this._resultIcon.remove_all_transitions();

        this._animationState = 'rising';

        this._audioLevel = 0;
        this._displayLevel = 0;

        this._resultIcon.visible = false;
        this._resultIcon.opacity = 0;

        for (const dot of this._dots)
            dot.opacity = 0;

        this._ball.set_position(centerX - 24, y);
        this._ball.translation_y = 65;
        this._ball.opacity = 255;
        this._ball.visible = true;

        this._pill.set_position(centerX - 24, y);
        this._pill.width = 48;
        this._pill.translation_y = 0;
        this._pill.opacity = 255;
        this._pill.visible = false;

        for (const bar of this._bars)
            bar.opacity = 0;

        this._armSafetyTimeout(1400, () => {
            if (
                this._animationState === 'rising' ||
                this._animationState === 'expanding'
            ) {
                log('[Skript] Overlay expand fallback');
                this._forceRecordingVisible();
            }
        });

        this._ball.ease({
            translation_y: 0,
            duration: 440,
            mode: Clutter.AnimationMode.EASE_OUT_CUBIC,

            onComplete: () => {
                if (
                    this._stopping ||
                    this._animationState !== 'rising'
                )
                    return;

                this._animationState = 'expanding';

                this._pill.visible = true;
                this._pill.width = 48;
                this._pill.set_position(centerX - 24, y);

                this._ball.ease({
                    opacity: 0,
                    duration: 220,
                    mode: Clutter.AnimationMode.EASE_IN_OUT_CUBIC,
                });

                this._pill.ease({
                    width: 156,
                    x: centerX - 78,
                    duration: 500,
                    mode: Clutter.AnimationMode.EASE_OUT_CUBIC,

                    onComplete: () => {
                        if (
                            this._stopping ||
                            this._animationState !== 'expanding'
                        )
                            return;

                        this._ball.visible = false;
                        this._animationState = 'visible';

                        for (const bar of this._bars) {
                            bar.ease({
                                opacity: 255,
                                duration: 280,
                                mode: Clutter.AnimationMode.EASE_IN_OUT_CUBIC,
                            });
                        }
                    },
                });
            },
        });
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

        this._clearResultTimeout();
        this._clearSafetyTimeout();
        this._animationState = 'result';

        for (const dot of this._dots)
            dot.opacity = 0;

        for (const bar of this._bars)
            bar.opacity = 0;

        const monitor = Main.layoutManager.primaryMonitor;

        if (!monitor)
            return;

        const centerX = Math.round(
            monitor.x + monitor.width / 2
        );

        const y = Math.round(
            monitor.y + monitor.height - 48 - 24
        );

        this._armSafetyTimeout(2600, () => {
            if (
                this._animationState === 'result' ||
                this._animationState === 'falling'
            ) {
                log('[Skript] Overlay result hide fallback');
                this._hideImmediately();
            }
        });

        this._pill.ease({
            width: 48,
            x: centerX - 24,
            duration: 420,
            mode: Clutter.AnimationMode.EASE_IN_OUT_CUBIC,

            onComplete: () => {
                if (
                    this._stopping ||
                    this._animationState !== 'result'
                )
                    return;

                this._pill.visible = false;

                this._ball.set_position(centerX - 24, y);
                this._ball.translation_y = 0;
                this._ball.opacity = 255;
                this._ball.visible = true;

                this._resultIcon.text = success ? '✓' : '×';
                this._resultIcon.visible = true;
                this._resultIcon.opacity = 0;

                this._resultIcon.ease({
                    opacity: 255,
                    duration: 250,
                    mode: Clutter.AnimationMode.EASE_IN_OUT_CUBIC,
                });

                this._clearResultTimeout();
                this._resultTimeoutId = GLib.timeout_add(
                    GLib.PRIORITY_DEFAULT,
                    750,
                    () => {
                        this._resultTimeoutId = null;

                        if (
                            this._stopping ||
                            this._animationState !== 'result'
                        )
                            return GLib.SOURCE_REMOVE;

                        this._animationState = 'falling';

                        this._ball.ease({
                            translation_y: 65,
                            opacity: 0,
                            duration: 480,
                            mode: Clutter.AnimationMode.EASE_IN_CUBIC,

                            onComplete: () => {
                                if (
                                    this._stopping ||
                                    this._animationState !== 'falling'
                                )
                                    return;

                                this._ball.visible = false;
                                this._resultIcon.visible = false;
                                this._animationState = 'hidden';
                            },
                        });

                        return GLib.SOURCE_REMOVE;
                    }
                );
            },
        });
    }

    // ----------------------------------------
    // HEARTBEAT WATCHDOG
    // ----------------------------------------

    _startWatchdog() {
        this._watchdogId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            1000,
            () => {
                if (this._stopping)
                    return GLib.SOURCE_REMOVE;

                if (this._lastHeartbeat === 0)
                    return GLib.SOURCE_CONTINUE;

                const elapsed =
                    GLib.get_monotonic_time() - this._lastHeartbeat;

                if (elapsed > 3_000_000) {
                    log('[Skript] Heartbeat lost. Hiding stale overlay.');

                    this._lastHeartbeat = 0;
                    this._hideImmediately();
                }

                return GLib.SOURCE_CONTINUE;
            }
        );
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

    _clearResultTimeout() {
        if (this._resultTimeoutId === null)
            return;

        GLib.Source.remove(this._resultTimeoutId);
        this._resultTimeoutId = null;
    }

    _clearSafetyTimeout() {
        if (this._safetyTimeoutId === null)
            return;

        GLib.Source.remove(this._safetyTimeoutId);
        this._safetyTimeoutId = null;
    }

    _armSafetyTimeout(ms, callback) {
        this._clearSafetyTimeout();
        this._safetyTimeoutId = GLib.timeout_add(
            GLib.PRIORITY_DEFAULT,
            ms,
            () => {
                this._safetyTimeoutId = null;

                if (!this._stopping)
                    callback();

                return GLib.SOURCE_REMOVE;
            }
        );
    }

    _forceRecordingVisible() {
        if (!this._pill || !this._ball || this._stopping)
            return;

        const monitor = Main.layoutManager.primaryMonitor;

        if (!monitor)
            return;

        const centerX = Math.round(monitor.x + monitor.width / 2);
        const y = Math.round(monitor.y + monitor.height - 48 - 24);

        this._pill.remove_all_transitions();
        this._ball.remove_all_transitions();

        this._ball.visible = false;
        this._ball.opacity = 0;
        this._ball.translation_y = 0;

        this._pill.visible = true;
        this._pill.opacity = 255;
        this._pill.width = 156;
        this._pill.translation_y = 0;
        this._pill.set_position(centerX - 78, y);

        this._animationState = 'visible';

        for (const bar of this._bars)
            bar.opacity = 255;

        for (const dot of this._dots)
            dot.opacity = 0;
    }

    // ----------------------------------------
    // HIDE OVERLAY IMMEDIATELY
    // ----------------------------------------

    _hideImmediately() {
        if (!this._pill || !this._ball)
            return;

        this._clearResultTimeout();
        this._clearSafetyTimeout();

        // Cancel active animations before hiding.
        this._pill.remove_all_transitions();
        this._ball.remove_all_transitions();

        if (this._resultIcon)
            this._resultIcon.remove_all_transitions();

        for (const bar of this._bars)
            bar.remove_all_transitions();

        for (const dot of this._dots)
            dot.remove_all_transitions();

        this._animationState = 'hidden';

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

        // Stop watchdog.
        if (this._watchdogId !== null) {
            GLib.Source.remove(this._watchdogId);
            this._watchdogId = null;
        }

        // Stop animation loop.
        if (this._animationId !== null) {
            GLib.Source.remove(this._animationId);
            this._animationId = null;
        }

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
