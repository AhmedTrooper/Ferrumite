# HTTP fetch

Ferrumite's host HTTP client is capability-gated and SSRF-protected:

```ts
import { fetch } from '@ferrumite/api/http';

const response = await fetch('https://api.example.com/profile', {
  method: 'GET',
  timeout_ms: 15_000,
});

if (response.ok) console.log(response.body_text);
```

Production limits are enforced before or during network I/O:

- request and response bodies: 10 MiB maximum;
- request headers: 128 entries and 64 KiB combined;
- timeout: 1–120,000 milliseconds;
- automatic redirects: disabled;
- private, loopback, metadata, and dangerous-scheme destinations: denied.

Grant `network:fetch` with URL and method scopes. Keep allowlists narrow; an
application permission never overrides Ferrumite's SSRF hard block.
