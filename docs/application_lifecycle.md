# Application lifecycle

Ferrumite applications can request a graceful framework shutdown with the typed API:

```ts
import { quit } from '@ferrumite/api/app';

document.querySelector('#quit')?.addEventListener('click', async () => {
  await quit();
});
```

Grant the calling window the lifecycle capability:

```json
{
  "permissions": {
    "rules": [
      { "identifier": "app:quit", "allow": ["*"] }
    ],
    "bindings": [
      {
        "windows": ["main"],
        "origins": ["ferrum://app"],
        "allow": ["app:quit"]
      }
    ]
  }
}
```

`quit()` signals Ferrumite's Main shutdown path. Main then performs the normal managed-process cleanup instead of abruptly exiting from JavaScript. The capability is not granted by default; secondary or remote-content windows should normally remain unable to terminate the application.

## Relaunch

```ts
import { relaunch } from '@ferrumite/api/app';

await relaunch(['--restored-session']);
```

`relaunch()` requires `app:relaunch`. Ferrumite validates at most 64 string
arguments, 4 KiB per argument and 64 KiB total. The replacement retries the
single-instance lock for at most five seconds while the old Main process
finishes graceful teardown. Ferrumite invokes the executable directly without
a shell, so arguments are never interpreted as shell syntax.

## Before exit

```ts
import { onBeforeExit } from '@ferrumite/api/app';

const unsubscribe = onBeforeExit(({ reason }) => {
  console.log(`application is exiting for: ${reason}`);
});
```

The event is delivered before the App helper receives its shutdown message and
has the typed reason `quit` or `relaunch`. It is observational and deliberately
not cancellable: security updates, process cleanup, and explicit user shutdown
cannot be held indefinitely by renderer JavaScript. Persist critical state
continuously instead of waiting for shutdown.

## Application identity

Use the runtime metadata API instead of duplicating package identity in frontend code:

```ts
import { getIdentifier, getName, getVersion } from '@ferrumite/api/app';

const [name, version, identifier] = await Promise.all([
  getName(),
  getVersion(),
  getIdentifier(),
]);
```

Grant `app:metadata` to windows that need this read-only information. The identifier follows the same precedence as framework startup: top-level `bundle_id`, then the deep-link bundle id, then Ferrumite's deterministic identifier derived from the application name.

## Framework paths

Use `getPath()` instead of hardcoding OS-specific locations:

```ts
import { getPath } from '@ferrumite/api/app';

const dataDirectory = await getPath('appData');
const temporaryDirectory = await getPath('temp');
const executable = await getPath('executable');
```

This API requires `app:path`. Only these three names are supported because they map to paths the runtime already owns and tests. It does not expose home directories, SSH locations, credential stores, or arbitrary environment-derived paths.

## Managed child-process shutdown

`process.shutdownAll(graceMs)` waits for framework-managed child processes to exit within the requested grace period and resolves to `{ ok: true }` when cleanup completes. The capability is `process:shutdown-all`; it is denied by default and should be granted only to trusted windows.

The process API also exposes typed results for `spawn()`, `list()`, `kill()`, and `killTree()`. Their result envelopes distinguish a process handle, a process summary list, a completed operation, and a killed-descendant count respectively; failures reject with the framework's typed invoke error.

## Helper crash recovery

When helper restart is enabled, trusted frontend code can observe a successful
replacement generation:

```ts
import { onHelperRecovered } from '@ferrumite/api/process';

const unsubscribe = onHelperRecovered(({ data }) => {
  console.log(`helper ${data.previous_pid} recovered as ${data.new_pid}`);
  console.log(`configured windows recreated: ${data.restored_windows.join(', ')}`);
});
```

Ferrumite emits `helper-recovered` only after the replacement helper is
registered and acknowledges successful native window and WebView creation for
every restored window. The acknowledgement barrier is bounded to 30 seconds.
The `attempt` field is the one-based restart attempt. Each listed window also
uses Ferrumite's persisted, monitor-clamped geometry when available.
Geometry is committed through a synced same-directory temporary file and
atomic replacement, so an interrupted write cannot expose partially serialized
JSON as current state. Failed writes remain dirty and are retried instead of
being silently treated as persisted.

Ferrumite also restores up to 32 successfully created runtime windows that
were still alive when the helper crashed. The recovery payload distinguishes
`configured_windows` from `runtime_windows`; `restored_windows` contains both.
Descriptors are acknowledged by the helper only after native window and
WebView creation succeeds, and native destruction removes them from Main's
live registry. Fully resolved asset-server URLs are not retained; restoration
re-resolves the bounded `html_path` descriptor against the current server.

This remains a bounded restoration contract. It does not restore JavaScript
heap state, DOM state, in-flight requests, or arbitrary application state.
Applications should persist durable state as it changes and rebuild page state
during normal startup.

If the configured restart budget is exhausted, Ferrumite emits
`helper-recovery-exhausted` with the completed `attempts` and configured
`max_attempts` values before returning the typed crash error. Treat this as a
terminal app-process failure for the current Main process.
