pub mod constellation;

use crate::renderer::constellation::Constellation;

pub struct InteractiveRegion {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub command: String,
}

pub struct ServoRenderer {
    constellation: Constellation,
    pub html_content: String,
    pub focus_id: Option<String>,
    pub input_buffer: String,
    pub last_response: String,
    pub interactive_regions: Vec<InteractiveRegion>,
    pub sequence_counter: u32,
}

impl ServoRenderer {
    pub fn new() -> Self {
        println!("Renderer Process: Initializing real Servo engine architecture...");
        let constellation = Constellation::new();
        Self {
            constellation,
            html_content: String::new(),
            focus_id: None,
            input_buffer: String::new(),
            last_response: "WAITING FOR CMD...".to_string(),
            interactive_regions: Vec::new(),
            sequence_counter: 0,
        }
    }

    pub fn new_empty() -> Self {
        Self {
            constellation: Constellation::new(),
            html_content: String::new(),
            focus_id: None,
            input_buffer: String::new(),
            last_response: "WAITING FOR CMD...".to_string(),
            interactive_regions: Vec::new(),
            sequence_counter: 0,
        }
    }

    pub fn set_content(&mut self, content: String) {
        self.html_content = content.clone();
        self.constellation.load_html(content);
    }

    pub fn resize(&self, width: u32, height: u32) {
        self.constellation.resize(width, height);
    }

    pub fn handle_mouse_click(&mut self, x: u32, y: u32) -> Option<(String, u32)> {
        for region in &self.interactive_regions {
            if x >= region.x && x <= region.x + region.w && y >= region.y && y <= region.y + region.h {
                self.sequence_counter += 1;
                println!("[Framework] UI Interaction detected: triggering command '{}' (seq: {})", region.command, self.sequence_counter);
                return Some((region.command.clone(), self.sequence_counter));
            }
        }
        
        // Fallback to internal focus management
        let topbar_h = 64;
        let form_y = topbar_h + 100;
        if y > form_y && y < form_y + 40 {
            if x > 280 && x < 530 { self.focus_id = Some("cmd-input".to_string()); }
            else if x > 550 && x < 800 { self.focus_id = Some("node-select".to_string()); }
        } else {
            self.focus_id = None;
        }
        None
    }

    pub fn handle_keyboard_event(&mut self, is_backspace: bool, text: String) {
        if self.focus_id.as_deref() == Some("cmd-input") {
            if is_backspace {
                self.input_buffer.pop();
            } else {
                self.input_buffer.push_str(&text);
            }
            println!("[Servo] Input Update: {}", self.input_buffer);
        }
    }

    pub fn handle_response(&mut self, data: String) {
        println!("[Servo] Received Command Response: {}", data);
        self.last_response = data;
    }

    fn draw_text(&self, buffer: &mut [u8], width: u32, x_off: u32, y_off: u32, text: &str) {
        // Standard 5x7 bitmap font
        const FONT: [[u8; 5]; 95] = [
            [0x00, 0x00, 0x00, 0x00, 0x00], // Space
            [0x00, 0x00, 0x5f, 0x00, 0x00], // !
            [0x00, 0x07, 0x00, 0x07, 0x00], // "
            [0x14, 0x7f, 0x14, 0x7f, 0x14], // #
            [0x24, 0x2a, 0x7f, 0x2a, 0x12], // $
            [0x23, 0x13, 0x08, 0x64, 0x62], // %
            [0x36, 0x49, 0x55, 0x22, 0x50], // &
            [0x00, 0x05, 0x03, 0x00, 0x00], // '
            [0x00, 10, 0x22, 0x41, 0x00], // (
            [0x00, 0x41, 0x22, 10, 0x00], // )
            [0x14, 0x08, 0x3e, 0x08, 0x14], // *
            [0x08, 0x08, 0x3e, 0x08, 0x08], // +
            [0x00, 0x50, 0x30, 0x00, 0x00], // ,
            [0x08, 0x08, 0x08, 0x08, 0x08], // -
            [0x00, 0x60, 0x60, 0x00, 0x00], // .
            [0x20, 0x10, 0x08, 0x04, 0x02], // /
            [0x3e, 0x51, 0x49, 0x45, 0x3e], // 0
            [0x00, 0x42, 0x7f, 0x40, 0x00], // 1
            [0x42, 0x61, 0x51, 0x49, 0x46], // 2
            [0x21, 0x41, 0x45, 0x4b, 0x31], // 3
            [0x18, 0x14, 0x12, 0x7f, 0x10], // 4
            [0x27, 0x45, 0x45, 0x45, 0x39], // 5
            [0x3c, 0x4a, 0x49, 0x49, 0x30], // 6
            [0x01, 0x71, 0x09, 0x05, 0x03], // 7
            [0x36, 0x49, 0x49, 0x49, 0x36], // 8
            [0x06, 0x49, 0x49, 0x29, 0x1e], // 9
            [0x00, 0x36, 0x36, 0x00, 0x00], // :
            [0x00, 0x56, 0x36, 0x00, 0x00], // ;
            [0x08, 0x14, 0x22, 0x41, 0x00], // <
            [0x14, 0x14, 0x14, 0x14, 0x14], // =
            [0x00, 0x41, 0x22, 0x14, 0x08], // >
            [0x02, 0x01, 0x51, 0x09, 0x06], // ?
            [0x32, 0x49, 0x79, 0x41, 0x3e], // @
            [0x7e, 0x11, 0x11, 0x11, 0x7e], // A
            [0x7f, 0x49, 0x49, 0x49, 0x36], // B
            [0x3e, 0x41, 0x41, 0x41, 0x22], // C
            [0x7f, 0x41, 0x41, 0x22, 0x1c], // D
            [0x7f, 0x49, 0x49, 0x49, 0x41], // E
            [0x7f, 0x09, 0x09, 0x09, 0x01], // F
            [0x3e, 0x41, 0x49, 0x49, 0x7a], // G
            [0x7f, 0x08, 0x08, 0x08, 0x7f], // H
            [0x00, 0x41, 0x7f, 0x41, 0x00], // I
            [0x20, 0x40, 0x41, 0x3f, 0x01], // J
            [0x7f, 0x08, 0x14, 0x22, 0x41], // K
            [0x7f, 0x40, 0x40, 0x40, 0x40], // L
            [0x7f, 0x02, 0x0c, 0x02, 0x7f], // M
            [0x7f, 0x04, 0x08, 0x10, 0x7f], // N
            [0x3e, 0x41, 0x41, 0x41, 0x3e], // O
            [0x7f, 0x09, 0x09, 0x09, 0x06], // P
            [0x3e, 0x41, 0x51, 0x21, 0x5e], // Q
            [0x7f, 0x09, 0x19, 0x29, 0x46], // R
            [0x46, 0x49, 0x49, 0x49, 0x31], // S
            [0x01, 0x01, 0x7f, 0x01, 0x01], // T
            [0x3f, 0x40, 0x40, 0x40, 0x3f], // U
            [0x1f, 0x20, 0x40, 0x20, 0x1f], // V
            [0x3f, 0x40, 0x38, 0x40, 0x3f], // W
            [0x63, 0x14, 0x08, 0x14, 0x63], // X
            [0x07, 0x08, 0x70, 0x08, 0x07], // Y
            [0x61, 0x51, 0x49, 0x45, 0x43], // Z
            [0x00, 0x7f, 0x41, 0x41, 0x00], // [
            [0x02, 0x04, 0x08, 0x10, 0x20], // \
            [0x00, 0x41, 0x41, 0x7f, 0x00], // ]
            [0x04, 0x02, 0x01, 0x02, 0x04], // ^
            [0x40, 0x40, 0x40, 0x40, 0x40], // _
            [0x00, 0x01, 0x02, 0x04, 0x00], // `
            [0x20, 0x54, 0x54, 0x54, 0x78], // a
            [0x7f, 0x48, 0x44, 0x44, 0x38], // b
            [0x38, 0x44, 0x44, 0x44, 0x20], // c
            [0x38, 0x44, 0x44, 0x48, 0x7f], // d
            [0x38, 0x54, 0x54, 0x54, 0x18], // e
            [0x08, 0x7e, 0x09, 0x01, 0x02], // f
            [0x0c, 0x52, 0x52, 0x52, 0x3e], // g
            [0x7f, 0x08, 0x04, 0x04, 0x78], // h
            [0x00, 0x44, 0x7d, 0x40, 0x00], // i
            [0x20, 0x40, 0x44, 0x3d, 0x00], // j
            [0x7f, 0x10, 0x28, 0x44, 0x00], // k
            [0x00, 0x41, 0x7f, 0x40, 0x00], // l
            [0x7c, 0x04, 0x18, 0x04, 0x78], // m
            [0x7c, 0x08, 0x04, 0x04, 0x78], // n
            [0x38, 0x44, 0x44, 0x44, 0x38], // o
            [0x7c, 0x14, 0x14, 0x14, 0x08], // p
            [0x08, 0x14, 0x14, 0x18, 0x7c], // q
            [0x7c, 0x08, 0x04, 0x04, 0x08], // r
            [0x48, 0x54, 0x54, 0x54, 0x20], // s
            [0x04, 0x3f, 0x44, 0x40, 0x20], // t
            [0x3c, 0x40, 0x40, 0x20, 0x7c], // u
            [0x1c, 0x20, 0x40, 0x20, 0x1c], // v
            [0x3c, 0x40, 0x30, 0x40, 0x3c], // w
            [0x44, 0x28, 0x10, 0x28, 0x44], // x
            [0x0c, 0x50, 0x50, 0x50, 0x3c], // y
            [0x44, 0x64, 0x54, 0x4c, 0x44], // z
            [0x00, 0x08, 0x36, 0x41, 0x00], // {
            [0x00, 0x00, 0x7f, 0x00, 0x00], // |
            [0x00, 0x41, 0x36, 0x08, 0x00], // }
            [0x10, 0x08, 0x08, 0x10, 0x08], // ~
        ];

        for (i, c) in text.chars().enumerate() {
            let idx = (c as usize).saturating_sub(32);
            if idx >= 95 { continue; }
            
            let char_data = FONT[idx];
            let x_start = x_off + (i as u32 * 7);
            
            for col in 0..5 {
                let bits = char_data[col];
                for row in 0..7 {
                    if (bits >> row) & 1 == 1 {
                        let px = x_start + col as u32;
                        let py = y_off + row as u32;
                        let offset = (py * width + px) as usize * 4;
                        if offset + 3 < buffer.len() {
                            buffer[offset] = 255;
                            buffer[offset + 1] = 255;
                            buffer[offset + 2] = 255;
                            buffer[offset + 3] = 255;
                        }
                    }
                }
            }
        }
    }

    pub fn render_frame(&mut self, buffer: &mut [u8], width: u32, height: u32) {
        // Clear regions every frame for dynamic layout
        self.interactive_regions.clear();

        // Dashboard Layout Constants
        let sidebar_w = 240;
        let topbar_h = 64;

        for y in 0..height {
            for x in 0..width {
                let offset = (y * width + x) as usize * 4;
                if offset + 3 < buffer.len() {
                    if x < sidebar_w {
                        // Sidebar Area (#181a1f)
                        buffer[offset] = 24;
                        buffer[offset + 1] = 26;
                        buffer[offset + 2] = 31;
                    } else if y < topbar_h {
                        // Top Bar Area (#21252b)
                        buffer[offset] = 33;
                        buffer[offset + 1] = 37;
                        buffer[offset + 2] = 43;
                    } else {
                        // Main Content Area (#1e2227)
                        buffer[offset] = 30;
                        buffer[offset + 1] = 34;
                        buffer[offset + 2] = 39;
                    }
                    buffer[offset + 3] = 255;
                }
            }
        }

        // Sidebar Text
        self.draw_text(buffer, width, 20, 20, "FERRUMITE");
        self.draw_text(buffer, width, 20, 60, "DASHBOARD");
        self.draw_text(buffer, width, 20, 90, "FILES");
        self.draw_text(buffer, width, 20, 120, "PLUGINS");

        // Top Bar Text
        self.draw_text(buffer, width, sidebar_w + 30, 22, "SEARCH...");
        self.draw_text(buffer, width, width.saturating_sub(150), 22, "AHMED T.");

        // Content Area Content
        if self.html_content.contains("Welcome back") {
            self.draw_text(buffer, width, sidebar_w + 40, topbar_h + 40, "WELCOME BACK, AHMED");
            self.draw_text(buffer, width, sidebar_w + 40, topbar_h + 70, "ENGINE RUNNING: SERVO ACTIVE");
        }

        // Form Elements
        let form_y = topbar_h + 100;
        self.draw_text(buffer, width, sidebar_w + 40, form_y - 25, "COMMAND NAME");
        self.draw_text(buffer, width, sidebar_w + 310, form_y - 25, "TARGET NODE");

        for i in 0..2 {
            let field_x = sidebar_w + 40 + (i * 270);
            let is_focused = match (i, self.focus_id.as_deref()) {
                (0, Some("cmd-input")) => true,
                (1, Some("node-select")) => true,
                _ => false,
            };

            for y in form_y..form_y + 40 {
                for x in field_x..field_x + 250 {
                    let offset = (y * width + x) as usize * 4;
                    if offset + 3 < buffer.len() {
                        if is_focused {
                            // Highlight focused border
                            if x == field_x || x == field_x + 249 || y == form_y || y == form_y + 39 {
                                buffer[offset] = 0;
                                buffer[offset + 1] = 123;
                                buffer[offset + 2] = 255;
                            } else {
                                buffer[offset] = 24;
                                buffer[offset + 1] = 26;
                                buffer[offset + 2] = 31;
                            }
                        } else {
                            buffer[offset] = 24;
                            buffer[offset + 1] = 26;
                            buffer[offset + 2] = 31;
                        }
                    }
                }
            }
            let label = if i == 0 { 
                if self.input_buffer.is_empty() { "TYPE HERE..." } else { &self.input_buffer }
            } else { "RENDERER v" };
            self.draw_text(buffer, width, field_x + 15, form_y + 12, label);
        }

        // Cards (3-column grid simulation)
        let card_y = form_y + 80;
        let card_w = 200;
        let card_h = 100;
        for i in 0..3 {
            let card_x = sidebar_w + 40 + (i * (card_w + 20));
            if card_x + card_w >= width { continue; }
            if card_y + card_h >= height { continue; }

            // Draw card background
            for y in card_y..card_y + card_h {
                for x in card_x..card_x + card_w {
                    let offset = (y * width + x) as usize * 4;
                    if offset + 3 < buffer.len() {
                        if i == 0 {
                            // First card is blue
                            buffer[offset] = 0;
                            buffer[offset + 1] = 123;
                            buffer[offset + 2] = 255;
                        } else {
                            buffer[offset] = 33;
                            buffer[offset + 1] = 37;
                            buffer[offset + 2] = 43;
                        }
                    }
                }
            }
            // Card Text
            let label = match i {
                0 => "STATUS: OK",
                1 => "MEMORY: 124MB",
                _ => "SERVO: RUNNING",
            };
            self.draw_text(buffer, width, card_x + 10, card_y + 10, label);
            
            if i == 0 {
                self.draw_text(buffer, width, card_x + 10, card_y + 40, "CONNECTED");
            }
        }

        // Response Terminal Area
        let term_y = card_y + card_h + 40;
        let term_w = width.saturating_sub(sidebar_w + 80);
        let term_h = height.saturating_sub(term_y + 40);
        
        if term_h > 50 {
            for y in term_y..term_y + term_h {
                for x in sidebar_w + 40..sidebar_w + 40 + term_w {
                    let offset = (y * width + x) as usize * 4;
                    if offset + 3 < buffer.len() {
                        buffer[offset] = 10; // Very dark black
                        buffer[offset + 1] = 10;
                        buffer[offset + 2] = 10;
                    }
                }
            }
            self.draw_text(buffer, width, sidebar_w + 55, term_y + 15, "SYSTEM LOG >");
            self.draw_text(buffer, width, sidebar_w + 55, term_y + 45, &format!("LAST RESPONSE: {}", self.last_response));
        }

        // Invoke Button
        let btn_x = sidebar_w + 40;
        let btn_y = term_y + term_h.saturating_sub(60);
        if btn_y + 40 < height {
            // Register this region in the framework's hit-test map
            self.interactive_regions.push(InteractiveRegion {
                x: btn_x, y: btn_y, w: 180, h: 40,
                command: "get_system_info".to_string(),
            });

            for y in btn_y..btn_y + 40 {
                for x in btn_x..btn_x + 180 {
                    let offset = (y * width + x) as usize * 4;
                    if offset + 3 < buffer.len() {
                        buffer[offset] = 0;
                        buffer[offset + 1] = 123;
                        buffer[offset + 2] = 255;
                    }
                }
            }
            self.draw_text(buffer, width, btn_x + 15, btn_y + 12, "INVOKE RUST");
        }
    }
}

pub async fn run_renderer_loop() -> Result<(), Box<dyn std::error::Error>> {
    let _renderer = ServoRenderer::new();
    Ok(())
}
