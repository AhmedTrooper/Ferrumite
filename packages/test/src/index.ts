import { spawn, ChildProcess } from 'child_process';
import { createServer, Server } from 'http';
import { WebSocketServer, WebSocket } from 'ws';
import * as fs from 'fs';
import * as path from 'path';

export interface TestAppOptions {
    cwd?: string;
    headless?: boolean;
}

export class FerrumTestDriver {
    private process: ChildProcess;
    private ws: WebSocket;
    private server: Server;
    private messageId = 0;
    private pendingRequests = new Map<number, { resolve: Function, reject: Function }>();
    private closed = false;

    constructor(process: ChildProcess, ws: WebSocket, server: Server) {
        this.process = process;
        this.ws = ws;
        this.server = server;

        this.ws.on('message', (data) => {
            const msg = JSON.parse(data.toString());
            if (msg.id !== undefined && this.pendingRequests.has(msg.id)) {
                const req = this.pendingRequests.get(msg.id)!;
                if (msg.error) req.reject(new Error(msg.error));
                else req.resolve(msg.result);
                this.pendingRequests.delete(msg.id);
            }
        });
    }

    // sends javascript strings over websocket to run inside the app's webview
    public async eval(script: string): Promise<any> {
        if (this.closed) throw new Error("TestDriver is closed");
        return new Promise((resolve, reject) => {
            const id = ++this.messageId;
            this.pendingRequests.set(id, { resolve, reject });
            this.ws.send(JSON.stringify({ id, script }));
        });
    }

    // simulates user interaction by running a click script on the matched element
    public async click(selector: string): Promise<void> {
        await this.eval(`
            (function() {
                const el = document.querySelector(${JSON.stringify(selector)});
                if (!el) throw new Error("Element not found: " + ${JSON.stringify(selector)});
                el.click();
            })()
        `);
    }

    // grabs the entire DOM content so we can assert on UI state
    public async readDOM(): Promise<string> {
        return await this.eval(`return document.body.innerHTML;`);
    }

    // terminates the app and tears down the test server to prevent resource leaks
    public async close(): Promise<void> {
        this.closed = true;
        if (this.process) {
            this.process.kill();
        }
        if (this.ws) {
            this.ws.close();
        }
        if (this.server) {
            this.server.close();
        }
    }
}

// starts the app with a mocked local server so we can control its webview context
export async function launch(options: TestAppOptions = {}): Promise<FerrumTestDriver> {
    const cwd = options.cwd || process.cwd();
    
    // Modify ferrum.config.json temporarily for headless mode (visible: false)
    const configPath = path.join(cwd, 'ferrum.config.json');
    let originalConfig = '';
    const isHeadless = options.headless !== false; // Default to true
    
    if (isHeadless && fs.existsSync(configPath)) {
        originalConfig = fs.readFileSync(configPath, 'utf8');
        try {
            const cfg = JSON.parse(originalConfig);
            if (!cfg.window) cfg.window = {};
            cfg.window.visible = false;
            fs.writeFileSync(configPath, JSON.stringify(cfg, null, 2));
        } catch (e) {
            console.warn("Could not modify ferrum.config.json for headless mode");
        }
    }

    return new Promise((resolve, reject) => {
        const server = createServer(async (req, res) => {
            try {
                let urlPath = req.url || '/';
                console.log("[Test Server] Request:", urlPath);
                if (urlPath === '/') urlPath = '/index.html';
                
                // Remove query strings
                urlPath = urlPath.split('?')[0];

                // Attempt to read from ui/ or dist/ depending on setup.
                let filePath = path.join(cwd, 'ui', urlPath.replace(/^\//, ''));
                if (!fs.existsSync(filePath)) {
                    filePath = path.join(cwd, 'dist', urlPath.replace(/^\//, ''));
                }

                if (!fs.existsSync(filePath)) {
                    res.statusCode = 404;
                    res.end('Not found');
                    return;
                }

                let content = fs.readFileSync(filePath);
                
                if (urlPath.endsWith('.html')) {
                    let html = content.toString('utf8');
                    // Inject our test shim websocket client
                    const injectedScript = `
                        <script>
                            (function() {
                                const ws = new WebSocket('ws://127.0.0.1:' + ${((server.address() as any).port)});
                                ws.onmessage = async (event) => {
                                    const msg = JSON.parse(event.data);
                                    if (msg.script) {
                                        try {
                                            const AsyncFunction = Object.getPrototypeOf(async function(){}).constructor;
                                            const fn = new AsyncFunction(msg.script);
                                            const result = await fn();
                                            ws.send(JSON.stringify({ id: msg.id, result }));
                                        } catch(e) {
                                            ws.send(JSON.stringify({ id: msg.id, error: e.toString() }));
                                        }
                                    }
                                };
                            })();
                        </script>
                    `;
                    html = html.replace('<head>', '<head>\\n' + injectedScript);
                    res.setHeader('Content-Type', 'text/html');
                    res.end(html);
                } else {
                    res.end(content);
                }
            } catch (err: any) {
                res.statusCode = 500;
                res.end(err.toString());
            }
        });

        const wss = new WebSocketServer({ server });
        
        let driverResolved = false;
        let appProcess: ChildProcess;

        wss.on('connection', (ws) => {
            if (!driverResolved) {
                driverResolved = true;
                resolve(new FerrumTestDriver(appProcess, ws, server));
                
                // Restore the original config
                if (originalConfig) {
                    fs.writeFileSync(configPath, originalConfig);
                }
            }
        });

        server.listen(0, '127.0.0.1', () => {
            const port = (server.address() as any).port;
            
            // Start the rust app with our test server injected
            appProcess = spawn('cargo', ['run'], {
                cwd,
                env: {
                    ...process.env,
                    FERRUM_DEV_SERVER: `http://127.0.0.1:${port}`
                },
                stdio: 'pipe'
            });

            appProcess.stdout?.on('data', (d) => console.log("[App]", d.toString().trim()));
            appProcess.stderr?.on('data', (d) => console.error("[App ERR]", d.toString().trim()));
            
            appProcess.on('error', (err) => {
                if (!driverResolved) {
                    reject(err);
                    if (originalConfig) fs.writeFileSync(configPath, originalConfig);
                }
            });
            
            appProcess.on('exit', () => {
                if (!driverResolved) {
                    reject(new Error("Ferrumite App exited before connecting to test driver"));
                    if (originalConfig) fs.writeFileSync(configPath, originalConfig);
                }
            });
        });
    });
}
