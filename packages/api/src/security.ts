export function onNavigationBlocked(cb: (e: unknown) => void): () => void { return window.ferrum.security.onNavigationBlocked(cb); }
