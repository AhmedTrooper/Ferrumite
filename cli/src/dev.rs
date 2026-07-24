use axum::{
    body::Body,
    extract::{Request, State, WebSocketUpgrade, FromRequestParts},
    extract::ws::{Message as AxumMessage, WebSocket},
    http::header,
    response::Response,
    routing::any,
    Router,
};
use reqwest::Client;
use std::process::Command;
use std::time::Duration;
use tokio::net::TcpListener;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message as TungsteniteMessage};

const INJECTED_SHIM: &str = include_str!("../../packages/api/shim.js");

#[derive(Clone)]
pub struct AppState {
    pub client: Client,
    pub target_url: String,
    pub target_ws: String,
}

pub fn run_dev_mode() -> Result<(), Box<dyn std::error::Error>> {
    println!("⚙️ Starting Ferrumite dev mode...");

    let has_npm_dev = std::path::Path::new("package.json").exists();
    let dev_url = if has_npm_dev {
        println!("🚀 Starting frontend bundler (npm run dev)...");
        let mut npm_cmd = Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" });
        npm_cmd.arg("run").arg("dev");
        let _ = npm_cmd.spawn(); 
        "http://127.0.0.1:5173".to_string()
    } else {
        "http://127.0.0.1:8080".to_string()
    };
    
    let target_ws = dev_url.replace("http://", "ws://");

    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let state = AppState {
            client: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            target_url: dev_url,
            target_ws,
        };

        let app = Router::new()
            .fallback(any(proxy_handler))
            .with_state(state);

        let proxy_port = 1420;
        let listener = TcpListener::bind(format!("127.0.0.1:{}", proxy_port)).await.unwrap();
        println!("🔄 Proxy listening on http://127.0.0.1:{}", proxy_port);

        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            println!("⚙️ Starting Ferrumite app in development mode...");
            let mut cmd = Command::new("cargo");
            cmd.arg("run")
               .env("FERRUM_DEV_SERVER", format!("http://127.0.0.1:{}", proxy_port));
            
            let mut child = cmd.spawn().expect("Failed to spawn cargo run");
            let status = child.wait().expect("Cargo run failed");
            std::process::exit(status.code().unwrap_or(1));
        });

        axum::serve(listener, app).await.unwrap();
    });

    Ok(())
}

async fn proxy_handler(
    State(state): State<AppState>,
    mut req: Request,
) -> Response {
    let path = req.uri().path_and_query().map(|x| x.as_str()).unwrap_or("/").to_string();
    
    // Check if it's a websocket upgrade request
    if let Some(upgrade) = req.headers().get(header::UPGRADE) {
        if upgrade.as_bytes().eq_ignore_ascii_case(b"websocket") {
            let target_ws = format!("{}{}", state.target_ws, path);
            let mut parts = req.into_parts();
            if let Ok(ws_upgrade) = WebSocketUpgrade::from_request_parts(&mut parts.0, &state).await {
                return ws_upgrade.on_upgrade(move |socket| handle_ws_proxy(socket, target_ws));
            }
            req = Request::from_parts(parts.0, parts.1);
        }
    }

    let target_url = format!("{}{}", state.target_url, path);
    
    let mut client_req = state.client.request(req.method().clone(), &target_url);
    for (k, v) in req.headers() {
        if k != header::HOST {
            client_req = client_req.header(k, v);
        }
    }
    
    let body_bytes = axum::body::to_bytes(req.into_body(), usize::MAX).await.unwrap_or_default();
    client_req = client_req.body(body_bytes);
    
    match client_req.send().await {
        Ok(res) => {
            let mut builder = Response::builder().status(res.status());
            
            let mut is_html = false;
            for (k, v) in res.headers() {
                builder = builder.header(k, v);
                if k == header::CONTENT_TYPE && v.as_bytes().starts_with(b"text/html") {
                    is_html = true;
                }
            }
            
            let bytes = res.bytes().await.unwrap_or_default();
            if is_html {
                let html = String::from_utf8_lossy(&bytes);
                let injected = format!("<script>\n{}\n</script>\n", INJECTED_SHIM);
                let new_html = html.replacen("<head>", &format!("<head>\n{}", injected), 1);
                
                builder = builder.header(header::CONTENT_LENGTH, new_html.len().to_string());
                builder.body(Body::from(new_html)).unwrap()
            } else {
                builder.body(Body::from(bytes)).unwrap()
            }
        }
        Err(_) => {
            Response::builder().status(502).body(Body::empty()).unwrap()
        }
    }
}

async fn handle_ws_proxy(client_ws: WebSocket, target_url: String) {
    if let Ok((server_ws, _)) = connect_async(&target_url).await {
        let (mut client_tx, mut client_rx) = client_ws.split();
        let (mut server_tx, mut server_rx) = server_ws.split();
        
        let client_to_server = async move {
            while let Some(Ok(msg)) = client_rx.next().await {
                let t_msg = match msg {
                    AxumMessage::Text(t) => TungsteniteMessage::Text(t.as_str().to_string().into()),
                    AxumMessage::Binary(b) => TungsteniteMessage::Binary(b.to_vec().into()),
                    AxumMessage::Ping(p) => TungsteniteMessage::Ping(p.to_vec().into()),
                    AxumMessage::Pong(p) => TungsteniteMessage::Pong(p.to_vec().into()),
                    AxumMessage::Close(_c) => TungsteniteMessage::Close(None),
                };
                if server_tx.send(t_msg).await.is_err() {
                    break;
                }
            }
        };
        
        let server_to_client = async move {
            while let Some(Ok(msg)) = server_rx.next().await {
                let a_msg = match msg {
                    TungsteniteMessage::Text(t) => AxumMessage::Text(t.as_str().to_string().into()),
                    TungsteniteMessage::Binary(b) => AxumMessage::Binary(b.to_vec().into()),
                    TungsteniteMessage::Ping(p) => AxumMessage::Ping(p.to_vec().into()),
                    TungsteniteMessage::Pong(p) => AxumMessage::Pong(p.to_vec().into()),
                    TungsteniteMessage::Close(_c) => AxumMessage::Close(None),
                    TungsteniteMessage::Frame(_) => continue,
                };
                if client_tx.send(a_msg).await.is_err() {
                    break;
                }
            }
        };
        
        tokio::select! {
            _ = client_to_server => {}
            _ = server_to_client => {}
        }
    }
}
