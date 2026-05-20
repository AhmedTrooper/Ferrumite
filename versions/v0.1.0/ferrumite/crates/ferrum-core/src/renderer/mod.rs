pub mod constellation;

use crate::renderer::constellation::Constellation;

pub struct InteractiveRegion {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub command: String,
}

/// A high-performance HTML/CSS renderer powered by the Servo engine.
/// Unlike a WebView, this is a bundled engine providing Electron-like consistency and power.
pub struct ServoRenderer {
    constellation: Constellation,
    pub html_content: String,
    pub interactive_regions: Vec<InteractiveRegion>,
    pub sequence_counter: u32,
    pub scroll_offset: i32,
}

impl ServoRenderer {
    pub fn new() -> Self {
        println!("[Ferrumite] Bootstrapping real Servo engine architecture...");
        let constellation = Constellation::new();
        
        Self {
            constellation,
            html_content: String::new(),
            interactive_regions: Vec::new(),
            sequence_counter: 0,
            scroll_offset: 0,
        }
    }

    pub fn new_empty() -> Self {
        Self {
            constellation: Constellation::new(),
            html_content: String::new(),
            interactive_regions: Vec::new(),
            sequence_counter: 0,
            scroll_offset: 0,
        }
    }

    /// Loads and parses HTML content using Servo's Script and Layout threads.
    pub fn set_content(&mut self, content: String) {
        println!("[Servo] Loading HTML content directly into constellation...");
        self.html_content = content.clone();
        self.constellation.load_html(content);
    }

    pub fn resize(&self, width: u32, height: u32) {
        self.constellation.resize(width, height);
    }

    pub fn handle_scroll(&mut self, _dx: i32, dy: i32) {
        self.scroll_offset = (self.scroll_offset - dy).max(0);
        // TODO: Propagate scroll to Servo's Layout thread
    }

    pub fn handle_hover(&mut self, _x: u32, _y: u32) {
        // TODO: Hit-test using Servo's display list
    }

    pub fn handle_mouse_click(&mut self, _x: u32, _y: u32) -> Option<(String, u32)> {
        // TODO: Hit-test using Servo's event dispatching
        None
    }

    pub fn handle_keyboard_event(&mut self, _is_backspace: bool, _text: String) {
        // TODO: Forward to Servo's Script thread
    }

    pub fn handle_response(&mut self, data: String) {
        println!("[Servo] Received Command Response: {}", data);
    }

    pub fn handle_emit_event(&mut self, data: String) {
        println!("[Servo] Received Emitted Event: {}", data);
    }

    /// Renders a frame using Servo's output.
    /// In production, this would use WebRender to write to the GPU surface or SHM.
    pub fn render_frame(&mut self, buffer: &mut [u8], _width: u32, _height: u32) {
        // The real painting happens via Servo's integration with WebRender.
        // For now, we clear the buffer to indicate the engine is active.
        for pixel in buffer.chunks_exact_mut(4) {
            pixel[0] = 30; // Dark background
            pixel[1] = 34;
            pixel[2] = 39;
            pixel[3] = 255;
        }

        // TODO: Hook up WebRender to paint Servo's display list into this buffer
    }
}

pub async fn run_renderer_loop() -> Result<(), Box<dyn std::error::Error>> {
    let _renderer = ServoRenderer::new();
    Ok(())
}
