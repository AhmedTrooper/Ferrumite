use thiserror::Error;

#[derive(Error, Debug)]
pub enum FerrumError {
    #[error("Engine core bootstrap failed: {0}")]
    BootstrapError(String),
    #[error("Failed to build window: {0}")]
    WindowBuildError(String),
    #[error("IPC communication error: {0}")]
    IpcError(String),
    #[error("An unknown error occurred")]
    Unknown,
}

pub type Result<T> = std::result::Result<T, FerrumError>;
