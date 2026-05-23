pub trait IpcHandler {
    fn handle_message(&self, message: String) -> String;
}

pub struct IpcManager {
    // Basic wrapper to extend later
}

impl IpcManager {
    pub fn new() -> Self {
        Self {}
    }
}

impl Default for IpcManager {
    fn default() -> Self {
        Self::new()
    }
}
