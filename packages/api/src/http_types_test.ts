import { HttpFetchResponse, fetch } from './http';

const response: Promise<HttpFetchResponse> = fetch('https://api.example.com/data', {
  method: 'POST',
  headers: { 'content-type': 'application/json' },
  body: '{}',
  timeout_ms: 30_000,
});

// @ts-expect-error HTTP headers must contain string values.
fetch('https://api.example.com/data', { headers: { authorization: 42 } });

void response;
