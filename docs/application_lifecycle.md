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
