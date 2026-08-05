(function() {
    window.__ferrum_callbacks = window.__ferrum_callbacks || {};
    window.__ferrum_listeners = window.__ferrum_listeners || {};
    window.__ferrum_binary_listeners = window.__ferrum_binary_listeners || {};
    window.__ferrum_window_listeners = window.__ferrum_window_listeners || {};
    window.__ferrum_process_listeners = window.__ferrum_process_listeners || {};
    window.__ferrum_proxy_listeners = window.__ferrum_proxy_listeners || {};
    window.__ferrum_notification_listeners = window.__ferrum_notification_listeners || {};
    window.__ferrum_process_stream_listeners = window.__ferrum_process_stream_listeners || { stdout: [], stderr: [] };
    window.__ferrum_callback_sequence = Number.isSafeInteger(window.__ferrum_callback_sequence)
        ? window.__ferrum_callback_sequence : 0;
    var INVOKE_TIMEOUT_MS = 30000;
    var MAX_PENDING_INVOKES = 256;
    var MAX_INVOKE_PAYLOAD_BYTES = 64 * 1024;
    function utf8ByteLength(value) {
        var length = 0;
        for (var index = 0; index < value.length; index += 1) {
            var code = value.charCodeAt(index);
            if (code < 0x80) length += 1;
            else if (code < 0x800) length += 2;
            else if (code >= 0xD800 && code <= 0xDBFF && index + 1 < value.length &&
                value.charCodeAt(index + 1) >= 0xDC00 && value.charCodeAt(index + 1) <= 0xDFFF) {
                length += 4;
                index += 1;
            } else length += 3;
        }
        return length;
    }
    var invokeTransport = Object.freeze({
        send: function(envelope) {
            var json = JSON.stringify(envelope);
            if (utf8ByteLength(json) > MAX_INVOKE_PAYLOAD_BYTES) {
                return Promise.reject(new Error('Ferrum invoke payload exceeds 64 KiB'));
            }
            return window.fetch('http://ferrum.invoke/?payload=' + encodeURIComponent(json), {
                method: 'POST'
            });
        }
    });
    window.ferrum = {
        // P-04: single, locked transport. The bridge URL is
        // `http://ferrum.invoke/`, the HTTP method is POST, and the
        // JSON payload rides the `?payload=` query-string parameter
        // because Servo 0.3.0's `WebResourceRequest` exposes
        // headers + method but NOT the request body. The shape and
        // URL are pinned by the bridge-contract drift test so any
        // shim or helper change shows up in CI.
        //
        // Bound: the helper enforces a 64 KiB cap on the decoded
        // payload (`MAX_INVOKE_PAYLOAD_BYTES`) so a malicious page
        // can't OOM the parser with a huge query string. The cap is
        // deliberately conservative — invoke payloads are command
        // + args, not bulk transfers.
        invoke: function(cmd, args) {
            return new Promise(function(resolve, reject) {
                if (Object.keys(window.__ferrum_callbacks).length >= MAX_PENDING_INVOKES) {
                    reject(new Error('Ferrum invoke queue is full'));
                    return;
                }
                window.__ferrum_callback_sequence += 1;
                if (!Number.isSafeInteger(window.__ferrum_callback_sequence)) {
                    window.__ferrum_callback_sequence = 1;
                }
                var id = 'cb_' + window.__ferrum_callback_sequence.toString(36);
                if (window.__ferrum_callbacks[id]) {
                    reject(new Error('Ferrum callback identifier collision'));
                    return;
                }
                var timeout = setTimeout(function() {
                    var callback = window.__ferrum_callbacks[id];
                    if (!callback) return;
                    delete window.__ferrum_callbacks[id];
                    callback.reject(new Error('Ferrum invoke timed out'));
                }, INVOKE_TIMEOUT_MS);
                window.__ferrum_callbacks[id] = {
                    resolve: function(value) { clearTimeout(timeout); resolve(value); },
                    reject: function(error) { clearTimeout(timeout); reject(error); }
                };
                invokeTransport.send({
                    id: id,
                    cmd: cmd,
                    window_label: window.__ferrum_window_label,
                    args: args || {}
                })
                    .catch(function(e) {
                        var callback = window.__ferrum_callbacks[id];
                        if (callback) {
                            delete window.__ferrum_callbacks[id];
                            callback.reject(e);
                        }
                    });
            });
        },
        listen: function(event, callback) {
            if (!window.__ferrum_listeners[event]) window.__ferrum_listeners[event] = [];
            window.__ferrum_listeners[event].push(callback);
            return function() {
                window.__ferrum_listeners[event] = window.__ferrum_listeners[event].filter(
                    function(cb) { return cb !== callback; });
            };
        },
        listen_binary: function(event, callback) {
            if (!window.__ferrum_binary_listeners[event]) window.__ferrum_binary_listeners[event] = [];
            window.__ferrum_binary_listeners[event].push(callback);
            return function() {
                window.__ferrum_binary_listeners[event] = window.__ferrum_binary_listeners[event].filter(
                    function(cb) { return cb !== callback; });
            };
        },
        emit: function(event, payload) {
            return window.ferrum.invoke('event:emit', { event: event, payload: payload });
        },
        fonts: {
            load: function(family, path, options) {
                options = options || {};
                return window.ferrum.invoke('font:load', { path: String(path) }).then(function(result) {
                    var escapedFamily = String(family).replace(/[\\"\n\r\f]/g, function(character) {
                        return '\\' + character;
                    });
                    var style = document.createElement('style');
                    var format = String(path).toLowerCase().endsWith('.woff2') ? 'woff2' : 'truetype';
                    style.setAttribute('data-ferrum-font', String(family));
                    style.textContent = '@font-face{font-family:"' + escapedFamily + '";src:url("' +
                        result.url + '") format("' + format + '");font-style:' +
                        (options.style || 'normal') + ';font-weight:' + (options.weight || 'normal') +
                        ';font-display:' + (options.display || 'swap') + ';}';
                    (document.head || document.documentElement).appendChild(style);
                    return { family: String(family), url: result.url };
                });
            }
        },
        window: {
            create: function(config) {
                return window.ferrum.invoke('window:create', config || {});
            },
            close: function(label) {
                return window.ferrum.invoke('window:close', { label: label });
            },
            confirmClose: function(label, confirm) {
                return window.ferrum.invoke('window:close-confirm', {
                    label: label, confirm: confirm !== false
                });
            },
            destroy: function(label) {
                return window.ferrum.invoke('window:destroy', { label: label });
            },
            goBack: function(label) {
                return window.ferrum.invoke('window:go-back', { label: label });
            },
            goForward: function(label) {
                return window.ferrum.invoke('window:go-forward', { label: label });
            },
            reload: function(label) {
                return window.ferrum.invoke('window:reload', { label: label });
            },
            minimize: function(label) { return window.ferrum.invoke('window:minimize', { label: label }); },
            maximize: function(label) { return window.ferrum.invoke('window:maximize', { label: label }); },
            show: function(label) { return window.ferrum.invoke('window:show', { label: label }); },
            hide: function(label) { return window.ferrum.invoke('window:hide', { label: label }); },
            focus: function(label) { return window.ferrum.invoke('window:focus', { label: label }); },
            setTitle: function(title, label) { return window.ferrum.invoke('window:set_title', { title: String(title), label: label }); },
            setResizable: function(resizable, label) { return window.ferrum.invoke('window:set_resizable', { resizable: !!resizable, label: label }); },
            setDecorations: function(decorations, label) { return window.ferrum.invoke('window:set_decorations', { decorations: !!decorations, label: label }); },
            setFullscreen: function(fullscreen, label) { return window.ferrum.invoke('window:set_fullscreen', { fullscreen: !!fullscreen, label: label }); },
            resize: function(width, height, label) { return window.ferrum.invoke('window:resize', { width: width, height: height, label: label }); },
            move: function(x, y, label) { return window.ferrum.invoke('window:move', { x: x, y: y, label: label }); },
            setMinSize: function(width, height, label) { return window.ferrum.invoke('window:set_min_size', { width: width, height: height, label: label }); },
            setMaxSize: function(width, height, label) { return window.ferrum.invoke('window:set_max_size', { width: width, height: height, label: label }); },
            center: function(label) { return window.ferrum.invoke('window:center', { label: label }); },
            drag: function(label) { return window.ferrum.invoke('window:drag', { label: label }); },
            setVibrancy: function(material, label) { return window.ferrum.invoke('window:set_vibrancy', { material: String(material), label: label }); },
            isVisible: function(label) { return window.ferrum.invoke('window:is_visible', { label: label }); },
            isMaximized: function(label) { return window.ferrum.invoke('window:is_maximized', { label: label }); },
            isMinimized: function(label) { return window.ferrum.invoke('window:is_minimized', { label: label }); },
            alwaysOnTop: function(always_on_top, label) { return window.ferrum.invoke('window:always_on_top', { always_on_top: !!always_on_top, label: label }); },
            setIcon: function(opts, label) {
                var payload = { label: label };
                if (opts.path) payload.path = String(opts.path);
                if (opts.rgba) payload.rgba = opts.rgba;
                if (opts.width) payload.width = opts.width;
                if (opts.height) payload.height = opts.height;
                return window.ferrum.invoke('window:set_icon', payload);
            },
            setTheme: function(theme, label) { return window.ferrum.invoke('window:set_theme', { theme: theme ? String(theme) : null, label: label }); },
            getPosition: function(label) { return window.ferrum.invoke('window:get_position', { label: label }); },
            getSize: function(label) { return window.ferrum.invoke('window:get_size', { label: label }); },
            onEvent: function(name, cb) {
                var key = String(name);
                if (!window.__ferrum_window_listeners[key]) {
                    window.__ferrum_window_listeners[key] = [];
                }
                window.__ferrum_window_listeners[key].push(cb);
                return function() {
                    window.__ferrum_window_listeners[key] = window.__ferrum_window_listeners[key].filter(
                        function(x) { return x !== cb; });
                };
            }
        },
        // P-16: Splash screen namespace. App code declares a window
        // labeled "splash" alongside "main" in ferrum.config.json;
        // once the main window's first frame has fired, the app code
        // calls `window.ferrum.splashscreen.close()` to tear down the
        // splash window and free its WebRender memory. The Rust side
        // forwards this to the App process's `WindowCommand::destroy`
        // path which closes the native window.
        splashscreen: {
            close: function(label) {
                return window.ferrum.invoke('splashscreen:close', {
                    label: label || 'splash'
                });
            }
        },
        process: {
            spawn: function(spec) {
                return window.ferrum.invoke('process:spawn', spec || {});
            },
            list: function() {
                return window.ferrum.invoke('process:list', {});
            },
            get: function(id) {
                return window.ferrum.invoke('process:get', { id: id });
            },
            kill: function(id, signal) {
                return window.ferrum.invoke('process:kill', {
                    id: id, signal: signal || 'term'
                });
            },
            killTree: function(id, graceMs) {
                return window.ferrum.invoke('process:kill-tree', {
                    id: id, grace_ms: graceMs == null ? 5000 : graceMs
                });
            },
            shutdownAll: function(graceMs) {
                return window.ferrum.invoke('process:shutdown-all', {
                    grace_ms: graceMs == null ? 5000 : graceMs
                });
            },
            onEvent: function(name, cb) {
                var key = String(name);
                if (!window.__ferrum_process_listeners[key]) {
                    window.__ferrum_process_listeners[key] = [];
                }
                window.__ferrum_process_listeners[key].push(cb);
                return function() {
                    window.__ferrum_process_listeners[key] = window.__ferrum_process_listeners[key].filter(
                        function(x) { return x !== cb; });
                };
            },
            onSpawned: function(cb) { return window.ferrum.process.onEvent('spawned', cb); },
            onExited: function(cb)  { return window.ferrum.process.onEvent('exited', cb); },
            onKilled: function(cb)  { return window.ferrum.process.onEvent('killed', cb); },
            onFailed: function(cb)  { return window.ferrum.process.onEvent('failed', cb); },
            onHelperStarted: function(cb) { return window.ferrum.process.onEvent('helper-started', cb); },
            onHelperCrashed: function(cb) { return window.ferrum.process.onEvent('helper-crashed', cb); },
            onHelperRecovered: function(cb) { return window.ferrum.process.onEvent('helper-recovered', cb); },
            onHelperRecoveryExhausted: function(cb) { return window.ferrum.process.onEvent('helper-recovery-exhausted', cb); },
            onWatchdogTimeout: function(cb) { return window.ferrum.process.onEvent('watchdog-timeout', cb); },
            onStdout: function(cb)  { return window.ferrum.process.onEvent('stdout', cb); },
            onStderr: function(cb)  { return window.ferrum.process.onEvent('stderr', cb); },
            onStdoutChunk: function(cb) {
                if (!window.__ferrum_process_stream_listeners.stdout)
                    window.__ferrum_process_stream_listeners.stdout = [];
                window.__ferrum_process_stream_listeners.stdout.push(cb);
                return function() {
                    window.__ferrum_process_stream_listeners.stdout =
                        window.__ferrum_process_stream_listeners.stdout.filter(
                            function(x) { return x !== cb; });
                };
            },
            onStderrChunk: function(cb) {
                if (!window.__ferrum_process_stream_listeners.stderr)
                    window.__ferrum_process_stream_listeners.stderr = [];
                window.__ferrum_process_stream_listeners.stderr.push(cb);
                return function() {
                    window.__ferrum_process_stream_listeners.stderr =
                        window.__ferrum_process_stream_listeners.stderr.filter(
                            function(x) { return x !== cb; });
                };
            },
            getTrimmed: function(bytes) {
                if (bytes instanceof Uint8Array) {
                    bytes = (typeof TextDecoder !== 'undefined')
                        ? new TextDecoder('utf-8').decode(bytes)
                        : Array.prototype.map.call(bytes, function(b) { return String.fromCharCode(b); }).join('');
                }
                if (typeof bytes !== 'string') return '';
                return bytes.replace(/^\s+|\s+$/g, '');
            }
        },
        http: {
            fetch: function(url, options) {
                options = options || {};
                return window.ferrum.invoke('http:fetch', {
                    url: url,
                    method: options.method || 'GET',
                    headers: options.headers || null,
                    body: options.body == null ? null : String(options.body),
                    timeout_ms: options.timeout_ms || options.timeout || null
                });
            }
        },
        net: {
            // Configure the proxy layer. `scope` is one of
            //   'call' | 'window' | 'app' | 'global'
            // `options` may include: http, https, fallback, no_proxy,
            // pac (a JS string body), scope_id, kind (off|manual|system|wpad|pac|inherited).
            // Passing { kind: 'off' } with no other fields clears the scope.
            config: function(scope, options) {
                return window.ferrum.invoke('proxy:config', {
                    scope: scope || 'global',
                    scope_id: options && options.scope_id ? options.scope_id : null,
                    kind: (options && options.kind) || 'manual',
                    http: (options && options.http) || null,
                    https: (options && options.https) || null,
                    fallback: (options && options.fallback) || null,
                    no_proxy: (options && options.no_proxy) || null,
                    pac: (options && options.pac) || null
                });
            },
            // Per-call proxy override used by `fetch` (set before calling
            // fetch to influence how this request is routed).
            setCallProxy: function(options) {
                return window.ferrum.net.config('call', options || {});
            },
            onEvent: function(name, cb) {
                var key = String(name);
                if (!window.__ferrum_proxy_listeners[key]) {
                    window.__ferrum_proxy_listeners[key] = [];
                }
                window.__ferrum_proxy_listeners[key].push(cb);
                return function() {
                    window.__ferrum_proxy_listeners[key] = window.__ferrum_proxy_listeners[key].filter(
                        function(x) { return x !== cb; });
                };
            },
            onConfigChanged: function(cb) { return window.ferrum.net.onEvent('config-changed', cb); }
        },
        config: {
            // `scope` is one of 'window' (with optional label) | 'app' | 'global'.
            // `path` is a dotted path (e.g. "ui.theme"). `value` is required for
            // 'set'. The handler on Main returns
            //   { ok: true, value: <json> }   on get / set success
            //   { ok: true }                  on remove / reset success
            //   { err: '<msg>' }              on failure
            _scopeToWire: function(scope, label) {
                if (typeof scope !== 'string') scope = 'app';
                if (scope === 'window') {
                    return { kind: 'window', label: label || null };
                }
                if (scope === 'global') return { kind: 'global' };
                return { kind: 'app' };
            },
            get: function(scope, path, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'get',
                    path: path
                });
            },
            set: function(scope, path, value, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'set',
                    path: path,
                    value: value == null ? null : value
                });
            },
            remove: function(scope, path, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'remove',
                    path: path
                });
            },
            reset: function(scope, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'reset'
                });
            },
            // Subscribe to live config changes. `cb` is invoked with
            //   { scope: { kind, label? }, path, value, origin }
            // where `origin` is 'memory' (direct mutation) or 'disk' (live
            // reload). The optional `scopeFilter` and `pathFilter` restrict
            // the events the listener receives (string prefix match on
            // path; '*' on scope matches every scope).
            onChange: function(cb, scopeFilter, pathFilter) {
                if (!window.__ferrum_config_listeners) {
                    window.__ferrum_config_listeners = { '*': [], by_path: {} };
                }
                var entry = { cb: cb, scope: scopeFilter || '*', path: pathFilter || null };
                window.__ferrum_config_listeners['*'].push(entry);
                return function() {
                    window.__ferrum_config_listeners['*'] =
                        window.__ferrum_config_listeners['*'].filter(function(x) {
                            return x !== entry;
                        });
                };
            }
        },
        secret: {
            // `key` names the secret. `value` is required for `set`. Returns
            //   { ok: true, value: '<string>' } on get
            //   { ok: true }                   on set / delete
            //   { err: '<msg>' }               on failure (including not-found)
            get: function(key) {
                return window.ferrum.invoke('secret:exec', {
                    key: String(key),
                    op: 'get'
                });
            },
            set: function(key, value) {
                return window.ferrum.invoke('secret:exec', {
                    key: String(key),
                    op: 'set',
                    value: value == null ? '' : String(value)
                });
            },
            remove: function(key) {
                return window.ferrum.invoke('secret:exec', {
                    key: String(key),
                    op: 'delete'
                });
            }
        },
        os: {
            // ── Notifications ──
            // Send a desktop notification. `spec` is an options object:
            //   { title, body?, icon?, timeoutMs?, actions?: [{id,label}], appIdentifier? }
            // Returns `{ ok: true, notificationId }`. Subscribe to
            // `onEvent` to receive action invocations / closes.
            notification: {
                send: function(spec) {
                    spec = spec || {};
                    var actions = (spec.actions || []).map(function(a) {
                        return { id: String(a.id), label: String(a.label) };
                    });
                    return window.ferrum.invoke('os:notification:send', {
                        title: String(spec.title == null ? '' : spec.title),
                        body: String(spec.body == null ? '' : spec.body),
                        icon: spec.icon ? String(spec.icon) : null,
                        timeout_ms: spec.timeoutMs == null ? null : spec.timeoutMs,
                        actions: actions,
                        app_identifier: spec.appIdentifier ? String(spec.appIdentifier) : null,
                        summary: spec.summary ? String(spec.summary) : null
                    });
                },
                cancel: function(notificationId) {
                    return window.ferrum.invoke('os:notification:cancel', {
                        notification_id: String(notificationId)
                    });
                },
                onEvent: function(cb) {
                    if (!window.__ferrum_notification_listeners) {
                        window.__ferrum_notification_listeners = [];
                    }
                    window.__ferrum_notification_listeners.push(cb);
                    return function() {
                        window.__ferrum_notification_listeners =
                            window.__ferrum_notification_listeners.filter(function(x) {
                                return x !== cb;
                            });
                    };
                }
            },
            // ── Native dialogs ──
            // Option objects mirror Rust; see crates/ferrum-os/src/dialogs.rs.
            dialog: {
                _openFileOpts: function(opts, multiple) {
                    opts = opts || {};
                    return {
                        multiple: !!multiple,
                        folder: false,
                        filters: (opts.filters || []).map(function(f) {
                            return { name: String(f.name), extensions: (f.extensions || []).map(String) };
                        }),
                        initial_dir: opts.initialDirectory ? String(opts.initialDirectory) : null,
                        initial_file: opts.initialFileName ? String(opts.initialFileName) : null,
                        title: opts.title ? String(opts.title) : null
                    };
                },
                _folderOpts: function(opts) {
                    opts = opts || {};
                    return {
                        multiple: false,
                        folder: true,
                        filters: [],
                        initial_dir: opts.initialDirectory ? String(opts.initialDirectory) : null,
                        initial_file: null,
                        title: opts.title ? String(opts.title) : null
                    };
                },
                _saveFileOpts: function(opts) {
                    opts = opts || {};
                    return {
                        filters: (opts.filters || []).map(function(f) {
                            return { name: String(f.name), extensions: (f.extensions || []).map(String) };
                        }),
                        initial_dir: opts.initialDirectory ? String(opts.initialDirectory) : null,
                        initial_file: opts.initialFileName ? String(opts.initialFileName) : null,
                        title: opts.title ? String(opts.title) : null,
                        default_extension: opts.defaultExtension ? String(opts.defaultExtension) : null
                    };
                },
                _messageOpts: function(opts) {
                    opts = opts || {};
                    return {
                        message: String(opts.message == null ? '' : opts.message),
                        title: opts.title ? String(opts.title) : null,
                        level: opts.level ? String(opts.level) : null,
                        buttons: (opts.buttons || []).map(String),
                        default_button: opts.defaultButton == null ? null : opts.defaultButton,
                        cancel_button: opts.cancelButton == null ? null : opts.cancelButton
                    };
                },
                openFile: function(opts) {
                    return window.ferrum.invoke('os:dialog:open-file', window.ferrum.os.dialog._openFileOpts(opts, false));
                },
                openFiles: function(opts) {
                    return window.ferrum.invoke('os:dialog:open-file', window.ferrum.os.dialog._openFileOpts(opts, true));
                },
                openFolder: function(opts) {
                    return window.ferrum.invoke('os:dialog:open-folder', window.ferrum.os.dialog._folderOpts(opts));
                },
                saveFile: function(opts) {
                    return window.ferrum.invoke('os:dialog:save-file', window.ferrum.os.dialog._saveFileOpts(opts));
                },
                message: function(opts) {
                    return window.ferrum.invoke('os:dialog:message', window.ferrum.os.dialog._messageOpts(opts));
                }
            },
            // ── Clipboard ──
            // Text reads/writes use UTF-8 strings. Image reads return
            //   { width, height, rgba_base64 }
            // Image writes accept either base64 string or Uint8Array in
            // `rgba`.
            clipboard: {
                _bytesToBase64: function(bytes) {
                    var bin = '';
                    var len = bytes.length;
                    for (var i = 0; i < len; i++) bin += String.fromCharCode(bytes[i]);
                    return btoa(bin);
                },
                readText: function() {
                    return window.ferrum.invoke('os:clipboard:read-text', {});
                },
                writeText: function(value) {
                    return window.ferrum.invoke('os:clipboard:write-text', { value: String(value == null ? '' : value) });
                },
                clearText: function() {
                    return window.ferrum.invoke('os:clipboard:clear-text', {});
                },
                readImage: function() {
                    return window.ferrum.invoke('os:clipboard:read-image', {});
                },
                writeImage: function(img) {
                    img = img || {};
                    var rgba = img.rgba;
                    var b64 = rgba instanceof Uint8Array
                        ? window.ferrum.os.clipboard._bytesToBase64(rgba)
                        : String(rgba);
                    return window.ferrum.invoke('os:clipboard:write-image', {
                        width: img.width,
                        height: img.height,
                        rgba_base64: b64
                    });
                }
            },
            shell: {
                openUrl: function(url) { return window.ferrum.shell.openUrl(url); },
                openPath: function(path) { return window.ferrum.shell.openPath(path); },
                showInFolder: function(path) { return window.ferrum.shell.showInFolder(path); }
            },
            // ── Node-compatible OS information. Each returns a Promise
            // resolving to the typed payload, except `env:read` which
            // requires the `os:env:read` permission. ────────────
            info: {
                platform: function() { return window.ferrum.invoke('os:platform', {}); },
                arch: function() { return window.ferrum.invoke('os:arch', {}); },
                type: function() { return window.ferrum.invoke('os:type', {}); },
                release: function() { return window.ferrum.invoke('os:release', {}); },
                hostname: function() { return window.ferrum.invoke('os:hostname', {}); },
                homedir: function() { return window.ferrum.invoke('os:homedir', {}); },
                tmpdir: function() { return window.ferrum.invoke('os:tmpdir', {}); },
                cpus: function() { return window.ferrum.invoke('os:cpus', {}); },
                totalmem: function() { return window.ferrum.invoke('os:totalmem', {}); },
                freemem: function() { return window.ferrum.invoke('os:freemem', {}); },
                uptime: function() { return window.ferrum.invoke('os:uptime', {}); }
            },
            env: {
                // Read a single env var. `name` is the env var name.
                // Resolves to { ok: true, name, value: string | null }
                // on success, or { ok: false, err: '...' } if the
                // `os:env:read` permission scope does not allow it.
                read: function(name) {
                    return window.ferrum.invoke('os:env:read', { name: String(name) });
                }
            }
        },
        shell: {
            openUrl: function(url) {
                return window.ferrum.invoke('shell:open-url', { url: String(url || '') });
            },
            openPath: function(path) {
                return window.ferrum.invoke('shell:open-path', { path: String(path || '') });
            },
            showInFolder: function(path) {
                return window.ferrum.invoke('shell:show-in-folder', { path: String(path || '') });
            }
        },
        shm: {
            _bytesToBase64: function(bytes) {
                var bin = '';
                for (var i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
                return btoa(bin);
            },
            _base64ToBytes: function(s) {
                var bin = atob(s || '');
                var out = new Uint8Array(bin.length);
                for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
                return out;
            },
            alloc: function(byteLen, opts) {
                return window.ferrum.invoke('shm:alloc', {
                    byte_len: Math.max(1, byteLen | 0),
                    share: !!(opts && opts.share)
                });
            },
            attach: function(id) {
                return window.ferrum.invoke('shm:attach', { id: String(id) });
            },
            write: function(id, offset, bytes) {
                var b64 = (bytes instanceof Uint8Array)
                    ? window.ferrum.shm._bytesToBase64(bytes)
                    : btoa(String(bytes));
                return window.ferrum.invoke('shm:write', {
                    id: String(id),
                    offset: offset | 0,
                    data_b64: b64
                });
            },
            read: function(id, offset, len) {
                return window.ferrum.invoke('shm:read', {
                    id: String(id),
                    offset: offset | 0,
                    len: len | 0
                }).then(function(r) {
                    if (!r || !r.ok) return null;
                    return window.ferrum.shm._base64ToBytes(r.value.data_b64);
                });
            },
            free: function(id) {
                return window.ferrum.invoke('shm:free', { id: String(id) });
            },
            share: function(id) {
                return window.ferrum.invoke('shm:share', { id: String(id) });
            }
        },
        tray: {
            // P-06: opt-in initialiser. Calling this at runtime
            // creates the system tray icon on the App process even if
            // `keep_alive_on_window_all_closed` is false. Idempotent —
            // subsequent calls are no-ops.
            init: function() {
                return window.ferrum.invoke('tray:init', {});
            },
            onTrayClick: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_tray_listeners) {
                    window.__ferrum_tray_listeners = [];
                }
                window.__ferrum_tray_listeners.push(cb);
                return function() {
                    window.__ferrum_tray_listeners =
                        window.__ferrum_tray_listeners.filter(function(x) { return x !== cb; });
                };
            },
            setTooltip: function(tooltip) {
                return window.ferrum.invoke('tray:set-tooltip', { tooltip: String(tooltip) });
            },
            setIcon: function(rgbaBase64, size) {
                return window.ferrum.invoke('tray:set-icon', { rgba: rgbaBase64, size: size || 32 });
            },
            setMenu: function(items) {
                return window.ferrum.invoke('tray:set-menu', { items: items });
            }
        },
        menu: {
            set: function(items) {
                return window.ferrum.invoke('menu:set', { items: items || [] });
            },
            onClick: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_menu_listeners) {
                    window.__ferrum_menu_listeners = [];
                }
                window.__ferrum_menu_listeners.push(cb);
                return function() {
                    window.__ferrum_menu_listeners =
                        window.__ferrum_menu_listeners.filter(function(x) { return x !== cb; });
                };
            }
        },
        shortcut: {
            registerGlobal: function(accelerator, id) {
                return window.ferrum.invoke('shortcut:registerGlobal', {
                    accelerator: String(accelerator),
                    id: String(id)
                });
            },
            unregisterGlobal: function(id) {
                return window.ferrum.invoke('shortcut:unregisterGlobal', {
                    id: String(id)
                });
            },
            onGlobalShortcut: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_global_shortcut_listeners) {
                    window.__ferrum_global_shortcut_listeners = [];
                }
                window.__ferrum_global_shortcut_listeners.push(cb);
                return function() {
                    window.__ferrum_global_shortcut_listeners =
                        window.__ferrum_global_shortcut_listeners.filter(function(x) { return x !== cb; });
                };
            }
        },
        app: {
            getMetadata: function() {
                return window.ferrum.invoke('app:metadata', {});
            },
            getPath: function(name) {
                return window.ferrum.invoke('app:path', { name: String(name) });
            },
            quit: function() {
                return window.ferrum.invoke('app:quit', {});
            },
            relaunch: function(args) {
                return window.ferrum.invoke('app:relaunch', { args: args || [] });
            },
            onBeforeExit: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_before_exit_listeners) window.__ferrum_before_exit_listeners = [];
                window.__ferrum_before_exit_listeners.push(cb);
                return function() {
                    window.__ferrum_before_exit_listeners = window.__ferrum_before_exit_listeners.filter(
                        function(x) { return x !== cb; });
                };
            },
            // ── Deep-link forwarding ──
            // Subscribe to incoming `myscheme://` URLs. The callback
            // receives an object:
            //   { urls: ['myscheme://...', ...], origin: 'cold-start' | 'secondary-instance', argv: [...] }
            // Returns a function that unsubscribes.
            onDeepLink: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_deeplink_listeners) {
                    window.__ferrum_deeplink_listeners = [];
                }
                window.__ferrum_deeplink_listeners.push(cb);
                return function() {
                    window.__ferrum_deeplink_listeners =
                        window.__ferrum_deeplink_listeners.filter(function(x) { return x !== cb; });
                };
            },
            // ── Secondary-instance forwarding ──
            // Fires whenever a second process tried to launch this
            // app and was redirected to the running primary. The
            // callback receives:
            //   { from_pid: <u32>, argv: [...], launched_at_ms: <u64> }
            onSecondInstance: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_secondary_listeners) {
                    window.__ferrum_secondary_listeners = [];
                }
                window.__ferrum_secondary_listeners.push(cb);
                return function() {
                    window.__ferrum_secondary_listeners =
                        window.__ferrum_secondary_listeners.filter(function(x) { return x !== cb; });
                };
            },
            // ── Launch args ──
            // Returns the argv the *current* process was started with
            // (as observed by the framework's Main process at boot).
            // Useful for cold-start routing — e.g. "did the user open
            // us with a file path?".
            getLaunchArgs: function() {
                // We publish argv via a `ferrum-launch-args` event
                // dispatched synchronously on shim load (below). The
                // caller can also re-read it at any time.
                return (window.__ferrum_launch_args || []).slice();
            }
        },
        updater: {
            // ── Auto-updater API ───────────────────────────────────
            //
            // `check()`           → manifest fetch + signature verify.
            //                       Resolves `{ ok, available, manifest? }`.
            // `download(manifest?, strategy?)`
            //                     → start a streaming background download.
            //                       Returns immediately with
            //                       `{ ok, phase: "downloading" }`; the
            //                       rest of the lifecycle arrives via
            //                       `onProgress` / `onApplied` / `onFailed`.
            // `applyNow(strategy?)` → acknowledge a staged update; the
            //                       framework performs the actual
            //                       atomic swap on next launch.
            // `cancel()`          → stop an in-flight download.
            //
            // All manifest arguments are the wire payload returned by
            // `check()` — pass it straight back without modification.
            check: function(opts) {
                opts = opts || {};
                return window.ferrum.invoke('updater:check', {
                    channel: opts.channel == null ? null : String(opts.channel)
                });
            },
            download: function(manifest, strategy) {
                var m = manifest || null;
                var s = strategy == null ? null : String(strategy);
                return window.ferrum.invoke('updater:download', {
                    manifest: m,
                    strategy: s
                });
            },
            applyNow: function(strategy) {
                var s = strategy == null ? null : String(strategy);
                return window.ferrum.invoke('updater:apply', { strategy: s });
            },
            cancel: function() {
                return window.ferrum.invoke('updater:cancel', {});
            },
            // Returns the local version string the framework booted
            // with. Sourced from `FERRUMITE_VERSION` at check-time; we
            // cache it for the lifetime of the page.
            getCurrentVersion: function() {
                return window.__ferrum_app_version || '0.0.0';
            },
            // ── Event subscriptions ─────────────────────────────────
            onAvailable: function(cb) {
                return window.ferrum.listen_binary
                    ? window.ferrum.listen('updater:available', cb)
                    : window.ferrum.listen('updater:available', cb);
            },
            onProgress: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_progress_listeners) {
                    window.__ferrum_update_progress_listeners = [];
                }
                window.__ferrum_update_progress_listeners.push(cb);
                return function() {
                    window.__ferrum_update_progress_listeners =
                        window.__ferrum_update_progress_listeners.filter(
                            function(x) { return x !== cb; });
                };
            },
            onApplied: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_applied_listeners) {
                    window.__ferrum_update_applied_listeners = [];
                }
                window.__ferrum_update_applied_listeners.push(cb);
                return function() {
                    window.__ferrum_update_applied_listeners =
                        window.__ferrum_update_applied_listeners.filter(
                            function(x) { return x !== cb; });
                };
            },
            onRolledBack: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_rollback_listeners) {
                    window.__ferrum_update_rollback_listeners = [];
                }
                window.__ferrum_update_rollback_listeners.push(cb);
                return function() {
                    window.__ferrum_update_rollback_listeners =
                        window.__ferrum_update_rollback_listeners.filter(
                            function(x) { return x !== cb; });
                };
            },
            onFailed: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_failed_listeners) {
                    window.__ferrum_update_failed_listeners = [];
                }
                window.__ferrum_update_failed_listeners.push(cb);
                return function() {
                    window.__ferrum_update_failed_listeners =
                        window.__ferrum_update_failed_listeners.filter(
                            function(x) { return x !== cb; });
                };
            }
        },
        fs: {
            // ── Helpers ────────────────────────────────────────────
            _bytesToBase64: function(bytes) {
                var bin = '';
                for (var i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
                return btoa(bin);
            },
            _base64ToBytes: function(s) {
                var bin = atob(s || '');
                var out = new Uint8Array(bin.length);
                for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
                return out;
            },
            // ── Read / write text + binary ────────────────────────
            readText: function(path) {
                return window.ferrum.invoke('fs:read-text', { path: String(path) });
            },
            // Returns a Promise<Uint8Array> on success, or Promise<null>
            // on backend error (mirrors shm:read). The Rust side returns
            //   { ok: true, bytes: '<base64>' }
            //   { err: '...' }
            readBytes: function(path) {
                return window.ferrum.invoke('fs:read-bytes', { path: String(path) })
                    .then(function(r) {
                        if (!r || !r.ok) return null;
                        return window.ferrum.fs._base64ToBytes(r.bytes);
                    });
            },
            writeText: function(path, content) {
                return window.ferrum.invoke('fs:write-text', {
                    path: String(path),
                    content: String(content == null ? '' : content)
                });
            },
            // `bytes` may be a Uint8Array or a base64 string.
            writeBytes: function(path, bytes) {
                var b64 = (bytes instanceof Uint8Array)
                    ? window.ferrum.fs._bytesToBase64(bytes)
                    : String(bytes);
                return window.ferrum.invoke('fs:write-bytes', {
                    path: String(path),
                    bytes: b64
                });
            },
            // ── Stat / list / exists ──────────────────────────────
            stat: function(path) {
                return window.ferrum.invoke('fs:stat', { path: String(path) });
            },
            readDir: function(path) {
                return window.ferrum.invoke('fs:list-dir', { path: String(path) });
            },
            exists: function(path) {
                return window.ferrum.invoke('fs:exists', { path: String(path) })
                    .then(function(r) { return !!(r && r.ok && r.exists); });
            },
            // ── Mutations ─────────────────────────────────────────
            mkdir: function(path) {
                return window.ferrum.invoke('fs:mkdir', { path: String(path) });
            },
            remove: function(path) {
                return window.ferrum.invoke('fs:remove', { path: String(path) });
            },
            rename: function(from, to) {
                return window.ferrum.invoke('fs:rename', {
                    from: String(from),
                    to: String(to)
                });
            },
            copy: function(from, to) {
                return window.ferrum.invoke('fs:copy', {
                    from: String(from),
                    to: String(to)
                });
            },
            // ── Watch ─────────────────────────────────────────────
            // Begin watching a filesystem path. Returns a Promise
            // that resolves to { ok: { id: "<uuid>" } } on success or
            // rejects with { err: "<msg>" } on failure (e.g. the path
            // doesn't exist or the fs:watch capability is denied).
            watch: function(path, recursive) {
                return window.ferrum.invoke('fs:watch', {
                    path: path,
                    recursive: recursive === true
                });
            },
            // Stop watching by id (the id returned from a previous
            // fs.watch call).
            unwatch: function(id) {
                return window.ferrum.invoke('fs:unwatch', { id: id });
            },
            // Subscribe to fs change events for a specific watch id.
            // cb is invoked with { id, path, kind } where kind is one
            // of 'created' | 'modified' | 'removed' | 'any'. Use
            // window.ferrum.listen('ferrum-fs-change', cb) directly
            // for a single subscription covering all watchers.
            onChange: function(id, cb) {
                if (!window.__ferrum_listeners['ferrum-fs-change']) {
                    window.__ferrum_listeners['ferrum-fs-change'] = [];
                }
                var wrapped = function(data) {
                    if (data && data.id === id) cb(data);
                };
                window.__ferrum_listeners['ferrum-fs-change'].push(wrapped);
                return function() {
                    window.__ferrum_listeners['ferrum-fs-change'] =
                        window.__ferrum_listeners['ferrum-fs-change'].filter(
                            function(x) { return x !== wrapped; });
                };
            }
        },
        plugin: {
            invoke: function(plugin_id, command, args) {
                return window.ferrum.invoke('plugin.invoke', {
                    plugin_id: plugin_id,
                    command: command,
                    args: args || {}
                });
            },
            list: function() {
                return window.ferrum.invoke('plugin:list', {});
            },
            kill: function(plugin_id) {
                return window.ferrum.invoke('plugin:kill', { plugin_id: plugin_id });
            },
            importFile: function(plugin_id, destination) {
                return window.ferrum.invoke('plugin:import-file', {
                    plugin_id: String(plugin_id),
                    destination: String(destination)
                });
            }
        }
    };
    window.__ferrum_launch_args = window.__ferrum_launch_args || [];
    window.addEventListener('ferrum-event', function(e) {
        var detail = e.detail || {};
        var eventName = detail.event;
        var data = detail.data;
        if (window.__ferrum_listeners[eventName]) {
            window.__ferrum_listeners[eventName].forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
        // P-06: when Main relays a tray event back to us via the
        // generic `EmitEvent` path (window_label = "*" keep-alive
        // scenario), the inner `ferrum-event` listener reaches this
        // branch but the `__ferrum_tray_listeners` registered via
        // `window.ferrum.tray.onTrayClick` would otherwise miss it.
        // Alias the event here so the tray API is single-source.
        if ((eventName === 'ferrum-tray-event' || eventName === 'ferrum-menu-event' || eventName === 'ferrum-global-shortcut') && window.__ferrum_tray_listeners) {
            window.__ferrum_tray_listeners.forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
        if ((eventName === 'ferrum-menu-event' || eventName === 'ferrum-tray-event' || eventName === 'ferrum-global-shortcut') && window.__ferrum_menu_listeners) {
            window.__ferrum_menu_listeners.forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-binary-event', function(e) {
        var detail = e.detail || {};
        var eventName = detail.event;
        var data = detail.data;
        if (window.__ferrum_binary_listeners[eventName]) {
            window.__ferrum_binary_listeners[eventName].forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-global-shortcut', function(e) {
        var detail = e.detail || {};
        if (window.__ferrum_global_shortcut_listeners) {
            window.__ferrum_global_shortcut_listeners.forEach(function(cb) {
                try { cb(detail); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-window-event', function(e) {
        var detail = e.detail || {};
        var kind = detail.kind;
        var label = detail.label;
        var data = detail.data;
        var fire = function(list, payload) {
            if (!list) return;
            list.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        };
        fire(window.__ferrum_window_listeners[kind], { label: label, data: data });
        fire(window.__ferrum_window_listeners['*'], { label: label, kind: kind, data: data });
    });
    window.addEventListener('ferrum-process-event', function(e) {
        var detail = e.detail || {};
        var kind = detail.kind;
        var id = detail.id;
        var pid = detail.pid;
        var data = detail.data;
        var knownKinds = {
            'helper-started': true,
            'helper-crashed': true,
            'helper-recovered': true,
            'helper-recovery-exhausted': true,
            'watchdog-timeout': true,
            'spawned': true,
            'exited': true,
            'killed': true,
            'failed': true,
            'stdout': true,
            'stderr': true
        };
        if (!knownKinds[kind] || typeof id !== 'string' || id.length === 0 || id.length > 256 ||
            !Number.isSafeInteger(pid) || pid < 0 || pid > 0xffffffff) {
            return;
        }
        if ((kind === 'helper-started' || kind === 'helper-crashed' || kind === 'helper-recovered' || kind === 'helper-recovery-exhausted' || kind === 'watchdog-timeout') &&
            (!data || data.role !== 'app-helper')) {
            return;
        }
        if (kind === 'helper-recovery-exhausted' &&
            (!Number.isSafeInteger(data.attempts) || data.attempts < 0 ||
             !Number.isSafeInteger(data.max_attempts) || data.max_attempts < 0 ||
             data.attempts > data.max_attempts)) {
            return;
        }
        if (kind === 'helper-recovered' &&
            (!Number.isSafeInteger(data.attempt) || data.attempt < 1 || data.attempt > 0xffffffff ||
             !Number.isSafeInteger(data.previous_pid) || data.previous_pid < 0 || data.previous_pid > 0xffffffff ||
             data.new_pid !== pid || !Array.isArray(data.restored_windows) ||
             !Array.isArray(data.configured_windows) || !Array.isArray(data.runtime_windows) ||
             data.restored_windows.some(function(label) {
                 return typeof label !== 'string' || label.length === 0 || label.length > 128;
             }) || data.configured_windows.concat(data.runtime_windows).some(function(label) {
                 return typeof label !== 'string' || label.length === 0 || label.length > 128;
             }))) {
            return;
        }
        var fire = function(list, payload) {
            if (!list) return;
            list.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        };
        fire(window.__ferrum_process_listeners[kind], { id: id, pid: pid, data: data });
        fire(window.__ferrum_process_listeners['*'], { id: id, pid: pid, kind: kind, data: data });
    });
    window.addEventListener('ferrum-proxy-event', function(e) {
        var detail = e.detail || {};
        var fire = function(list, payload) {
            if (!list) return;
            list.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        };
        fire(window.__ferrum_proxy_listeners[detail.event], detail.data);
        fire(window.__ferrum_proxy_listeners['*'], detail);
    });
    window.addEventListener('ferrum-config-changed', function(e) {
        var detail = e.detail || {};
        var scope = detail.scope || { kind: 'app' };
        var path = String(detail.path || '*');
        var matches = function(entry) {
            if (entry.scope && entry.scope !== '*') {
                var want = entry.scope;
                var have = scope.kind || 'app';
                if (want !== have) return false;
                if (want === 'window' && entry.label && scope.label !== entry.label) return false;
            }
            if (entry.path) {
                if (entry.path !== path && path.indexOf(entry.path) !== 0) return false;
            }
            return true;
        };
        var list = (window.__ferrum_config_listeners || {})['*'] || [];
        list.forEach(function(entry) {
            if (matches(entry)) {
                try { entry.cb(detail); } catch(err) { console.error(err); }
            }
        });
    });
    window.addEventListener('ferrum-notification-event', function(e) {
        var detail = e.detail || {};
        var list = window.__ferrum_notification_listeners || [];
        list.forEach(function(cb) {
            try { cb(detail); } catch(err) { console.error(err); }
        });
    });
    window.addEventListener('ferrum-process-stream-chunk', function(e) {
        var detail = e.detail || {};
        var channel = detail.channel === 'stderr' ? 'stderr' : 'stdout';
        var out = window.ferrum.shm._base64ToBytes(detail.data_b64 || '');
        var payload = {
            id: detail.id,
            channel: channel,
            seq: detail.seq,
            offsetInStream: detail.offsetInStream,
            bytes: out,
            getTrimmed: function() { return window.ferrum.process.getTrimmed(out); }
        };
        var list = (window.__ferrum_process_stream_listeners || {})[channel] || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
    });
    window.addEventListener('ferrum-deeplink', function(e) {
        var detail = e.detail || {};
        var urls = Array.isArray(detail.urls) ? detail.urls.slice() : [];
        var origin = detail.origin === 'secondary-instance' ? 'secondary-instance' : 'cold-start';
        var argv = Array.isArray(detail.argv) ? detail.argv.slice() : [];
        var payload = { urls: urls, origin: origin, argv: argv };
        var list = window.__ferrum_deeplink_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        // Fire the deep links into the global `ferrum-listener`
        // registry so `ferrum.app.listen("deeplink", cb)` works too.
        if (window.__ferrum_listeners['deeplink']) {
            window.__ferrum_listeners['deeplink'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-secondary-instance', function(e) {
        var detail = e.detail || {};
        var payload = {
            from_pid: detail.from_pid == null ? 0 : detail.from_pid,
            argv: Array.isArray(detail.argv) ? detail.argv.slice() : [],
            launched_at_ms: detail.launched_at_ms == null ? 0 : detail.launched_at_ms
        };
        var list = window.__ferrum_secondary_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['secondary-instance']) {
            window.__ferrum_listeners['secondary-instance'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-update-available', function(e) {
        var detail = e.detail || {};
        var payload = {
            manifest: detail.manifest || null,
            currentSupported: !!detail.currentSupported
        };
        var list = window.__ferrum_update_available_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['updater:available']) {
            window.__ferrum_listeners['updater:available'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-update-progress', function(e) {
        var detail = e.detail || {};
        var payload = {
            phase: String(detail.phase || ''),
            percent: detail.percent == null ? 0 : detail.percent,
            downloaded: detail.downloaded == null ? 0 : detail.downloaded,
            total: detail.total == null ? 0 : detail.total,
            note: detail.note == null ? null : String(detail.note)
        };
        var list = window.__ferrum_update_progress_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        // Surface a generic failure hook: if the phase flips to
        // "failed" we also fan out to onFailed listeners so callers
        // can hook one without subscribing to both.
        if (payload.phase === 'failed') {
            var failed = window.__ferrum_update_failed_listeners || [];
            failed.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
            if (window.__ferrum_listeners['updater:failed']) {
                window.__ferrum_listeners['updater:failed'].forEach(function(cb) {
                    try { cb(payload); } catch(err) { console.error(err); }
                });
            }
        }
    });
    window.addEventListener('ferrum-update-applied', function(e) {
        var detail = e.detail || {};
        var payload = {
            version: String(detail.version || ''),
            channel: String(detail.channel || ''),
            strategy: String(detail.strategy || 'on-quit')
        };
        var list = window.__ferrum_update_applied_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['updater:applied']) {
            window.__ferrum_listeners['updater:applied'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-update-rolled-back', function(e) {
        var detail = e.detail || {};
        var payload = {
            previousVersion: String(detail.previousVersion || ''),
            reason: detail.reason == null ? '' : String(detail.reason)
        };
        var list = window.__ferrum_update_rollback_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['updater:rolled-back']) {
            window.__ferrum_listeners['updater:rolled-back'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-tray-event', function(e) {
        var detail = e.detail || {};
        if (window.__ferrum_tray_listeners) {
            window.__ferrum_tray_listeners.forEach(function(cb) {
                try { cb(detail); } catch(err) { console.error(err); }
            });
        }
    });
    // P-25: navigation allowlist \u2014 fires when request_navigation denies a URL.
    window.__ferrum_nav_blocked_listeners = window.__ferrum_nav_blocked_listeners || [];
    window.addEventListener('ferrum-navigation-blocked', function(e) {
        var detail = e.detail || {};
        window.__ferrum_nav_blocked_listeners.forEach(function(cb) {
            try { cb(detail); } catch(err) { console.error(err); }
        });
    });
    window.addEventListener('ferrum-before-exit', function(e) {
        var detail = e.detail || {};
        var listeners = window.__ferrum_before_exit_listeners || [];
        listeners.forEach(function(cb) {
            try { cb(detail); } catch(err) { console.error(err); }
        });
    });
    // Extend ferrum.security namespace so app code can subscribe.
    if (window.ferrum) {
        window.ferrum.security = {
            onNavigationBlocked: function(cb) {
                window.__ferrum_nav_blocked_listeners.push(cb);
                return function() {
                    window.__ferrum_nav_blocked_listeners = window.__ferrum_nav_blocked_listeners.filter(
                        function(x) { return x !== cb; });
                };
            }
        };
    }

    // ── P-05: context isolation ────────────────────────────────────────
    // Page scripts run in the same JS world as the shim (Servo
    // doesn't yet expose a true isolated world). Two guarantees the
    // shim can still provide, even from the page world:
    //
    //   1. `window.ferrum` is non-writable and non-configurable.
    //      Page code cannot `window.ferrum = {...}` to swap the
    //      bridge with a hostile one.
    //   2. The bridge object itself is frozen, so individual methods
    //      (`invoke`, `listen`, `emit`, etc.) cannot be replaced
    //      via property assignment either.
    //
    // What this DOES NOT defend:
    //   - Page code that genuinely needs the bridge still has it.
    //     If a page is trusted enough to be loaded, it's trusted
    //     enough to call any handler the user granted.
    //   - The bridge can still be patched by reinstalling this shim
    //     itself (it's the same world). Anything that defeats a
    //     shim-from-the-same-world defeats contextIsolation
    //     entirely; Electron's `contextBridge` solves this with a
    //     true isolated world, which Servo doesn't have yet. P-05
    //     long-term: track Servo's isolated-world progress.
    //
    // We re-bind through `Object.defineProperty` so the property
    // descriptor is non-configurable; without this, a `delete`
    // would remove the binding and `window.ferrum = {...}` would
    // silently replace the bridge.
    try {
        Object.freeze(window.ferrum);
        Object.defineProperty(window, 'ferrum', {
            value: window.ferrum,
            writable: false,
            configurable: false,
            enumerable: true,
        });
    } catch (e) {
        console.error('[ferrum] failed to seal window.ferrum:', e);
    }
})();
