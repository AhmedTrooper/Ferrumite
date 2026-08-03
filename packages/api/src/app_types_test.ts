import { AppMetadata, AppPathName, BeforeExitEvent, DeepLinkEvent, DeepLinkOrigin, SecondInstanceEvent, getIdentifier, getMetadata, getName, getPath, getVersion, onBeforeExit, onDeepLink, onSecondInstance, quit, relaunch } from './app';

const origin: DeepLinkOrigin = 'cold-start';
// @ts-expect-error P-40: origins are a closed union.
const invalidOrigin: DeepLinkOrigin = 'browser';
const deepLink: DeepLinkEvent = { urls: ['myapp://settings'], origin, argv: [] };
// @ts-expect-error P-40: deep-link URLs are strings.
const invalidDeepLink: DeepLinkEvent = { urls: [42], origin, argv: [] };
const secondInstance: SecondInstanceEvent = { from_pid: 42, argv: [], launched_at_ms: 1 };

onDeepLink((event) => event.urls.map((url) => url.toUpperCase()));
onSecondInstance((event) => event.argv.join(' '));
const quitting: Promise<void> = quit();
const metadata: Promise<AppMetadata> = getMetadata();
const name: Promise<string> = getName();
const version: Promise<string> = getVersion();
const identifier: Promise<string> = getIdentifier();
const pathName: AppPathName = 'appData';
const appDataPath: Promise<string> = getPath(pathName);
const relaunching: Promise<void> = relaunch(['--safe']);
const beforeExit: BeforeExitEvent = { reason: 'quit' };
onBeforeExit((event) => event.reason.toUpperCase());
// @ts-expect-error relaunch arguments are strings only.
relaunch([42]);
// @ts-expect-error path names are a closed, framework-supported union.
getPath('sshKeys');

void invalidOrigin;
void deepLink;
void invalidDeepLink;
void secondInstance;
void quitting;
void metadata;
void name;
void version;
void identifier;
void appDataPath;
void relaunching;
void beforeExit;
