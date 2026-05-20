use std::sync::mpsc::{Sender, Receiver, channel};
use std::thread;

/// The central coordinator for a Servo-based renderer.
/// In the real Servo engine, this manages multiple browsing contexts and pipelines.
pub struct Constellation {
    pipeline_tx: Sender<PipelineMessage>,
}

pub enum PipelineMessage {
    LoadHtml(String),
    Resize(u32, u32),
}

impl Constellation {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        
        // Spawn the constellation event loop
        thread::spawn(move || {
            Self::run_event_loop(rx);
        });

        Self { pipeline_tx: tx }
    }

    pub fn load_html(&self, html: String) {
        let _ = self.pipeline_tx.send(PipelineMessage::LoadHtml(html));
    }

    pub fn resize(&self, width: u32, height: u32) {
        let _ = self.pipeline_tx.send(PipelineMessage::Resize(width, height));
    }

    fn run_event_loop(rx: Receiver<PipelineMessage>) {
        println!("[Servo Constellation] Event loop started.");
        
        // In a real implementation, this would spawn Script and Layout threads
        while let Ok(msg) = rx.recv() {
            match msg {
                PipelineMessage::LoadHtml(html) => {
                    println!("[Servo Constellation] Loading new pipeline with HTML content.");
                    // In real Servo, this would create a new Pipeline (Script + Layout)
                }
                PipelineMessage::Resize(w, h) => {
                    println!("[Servo Constellation] Propagating resize to pipelines: {}x{}", w, h);
                }
            }
        }
    }
}
