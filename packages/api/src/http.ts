export interface HttpFetchOptions {
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  timeout_ms?: number;
}

export interface HttpFetchResponse {
  status: number;
  ok: boolean;
  headers: Record<string, string>;
  body: string;
  body_text: string;
  body_b64: string;
}

export function fetch(url: string, options?: HttpFetchOptions): Promise<HttpFetchResponse> {
  return window.ferrum.http.fetch(url, options) as Promise<HttpFetchResponse>;
}
