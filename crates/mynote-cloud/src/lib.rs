#[path = "../../mynote-sync/src/protocol.rs"]
pub mod protocol;
#[cfg(target_arch = "wasm32")]
mod service;
#[cfg(any(target_arch = "wasm32", test))]
mod updates;
