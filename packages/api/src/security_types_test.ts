import { NavigationBlockedEvent, onNavigationBlocked } from './security';

const event: NavigationBlockedEvent = { url: 'https://example.com' };
onNavigationBlocked((blocked) => blocked.url.toUpperCase());

// @ts-expect-error blocked-navigation URLs are always strings.
const invalid: NavigationBlockedEvent = { url: 42 };

void event;
void invalid;
