//! Error types for the SHM bridge.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ShmError {
    #[error("shm segment not found: {0}")]
    NotFound(String),
    #[error("shm segment already exists: {0}")]
    AlreadyExists(String),
    #[error("requested size {0} bytes exceeds maximum {1}")]
    TooLarge(usize, usize),
    #[error("offset+len {0} exceeds segment size {1}")]
    OutOfRange(usize, usize),
    #[error("backend error: {0}")]
    Backend(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

pub type ShmResult<T> = Result<T, ShmError>;
