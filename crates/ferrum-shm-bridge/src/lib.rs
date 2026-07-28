//! `ferrum-shm-bridge` — friendly SHM segment registry.
//!
//! Wraps the low-level [`ferrum_shm::FerrumShm`] allocation primitive behind
//! a `DashMap<OsId, Arc<FerrumShm>>` so callers can `alloc`, `write`, `read`,
//! `share`, `free`, and `attach` by OS id without juggling `ShmemConf`
//! directly. The OS id is what crosses the IPC wire — receivers re-attach
//! by string, so no platform-specific handle (POSIX shm fd / Windows
//! `HANDLE`) is ever serialized.
//!
//! Thread-safety: the `DashMap` is `Send + Sync`. Each `FerrumShm` segment
//! carries its own atomic state header (Idle / Writing / ReadyToRead) so
//! producers and consumers can handshake without an external mutex.

pub mod error;
pub mod handle;
pub mod ops;
pub mod registry;
pub mod wire;

pub use error::{ShmError, ShmResult};
pub use handle::ShmHandle;
pub use registry::ShmRegistry;
pub use wire::ShmSegmentMeta;
