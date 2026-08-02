export interface NavigationBlockedEvent {
  url: string;
}

export function onNavigationBlocked(cb: (event: NavigationBlockedEvent) => void): () => void {
  return window.ferrum.security.onNavigationBlocked(cb as (event: unknown) => void);
}
