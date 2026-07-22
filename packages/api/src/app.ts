export function onDeepLink(cb: (e: any) => void): () => void { return window.ferrum.app.onDeepLink(cb); }
export function onSecondInstance(cb: (e: any) => void): () => void { return window.ferrum.app.onSecondInstance(cb); }
export function getLaunchArgs(): string[] { return window.ferrum.app.getLaunchArgs(); }
