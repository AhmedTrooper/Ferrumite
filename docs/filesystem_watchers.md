# Filesystem watchers

`fs.watch()` creates a capability-gated native watcher and returns an opaque
handle. Always call `unwatch()` when the subscription is no longer needed:

```ts
import { unwatch, watch, onChange } from '@ferrumite/api/fs';

const result = await watch('/path/to/project', true);
if ('ok' in result) {
  const stopEvents = onChange(result.ok.id, (event) => {
    console.log(event.kind, event.path);
  });
  // Later:
  stopEvents();
  await unwatch(result.ok.id);
}
```

Ferrumite enforces a maximum of 32 live filesystem watchers per application
process. The limit protects native descriptors and watcher threads when a page
is compromised or forgets to release handles. All remaining watchers are
dropped automatically when the Main core shuts down.
