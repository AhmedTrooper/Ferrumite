use thiserror::Error;

#[derive(Error, Debug)]
pub enum FerrumError {
    #[error("Engine core bootstrap failed: {0}")]
    BootstrapError(String),
    #[error("Failed to build window: {0}")]
    WindowBuildError(String),
    #[error("IPC communication error: {0}")]
    IpcError(String),
    #[error("app helper exited after {attempts} restart attempts (exit code: {exit_code:?})")]
    AppHelperCrashed {
        attempts: u32,
        exit_code: Option<i32>,
    },
    #[error("An unknown error occurred")]
    Unknown,
}

pub type Result<T> = std::result::Result<T, FerrumError>;
