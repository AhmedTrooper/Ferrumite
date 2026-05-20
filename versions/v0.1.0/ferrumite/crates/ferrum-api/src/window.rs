pub struct WindowBuilder {
    title: String,
    width: f64,
    height: f64,
    resizable: bool,
}

impl WindowBuilder {
    pub fn new() -> Self {
        Self {
            title: "Ferrumite App".to_string(),
            width: 800.0,
            height: 600.0,
            resizable: true,
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn inner_size(mut self, width: f64, height: f64) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }

    pub(crate) fn build_attributes(&self) -> winit::window::WindowAttributes {
        winit::window::WindowAttributes::default()
            .with_title(&self.title)
            .with_inner_size(winit::dpi::LogicalSize::new(self.width, self.height))
            .with_resizable(self.resizable)
    }
}

impl Default for WindowBuilder {
    fn default() -> Self {
        Self::new()
    }
}
