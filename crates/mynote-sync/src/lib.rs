pub mod client;
pub mod engine;
pub mod protocol;
use anyhow::Result;
pub use engine::SyncEngine;
use protocol::SyncOperation;
pub trait Remote {
    fn changes(&self, after: i64, snapshot: bool) -> Result<Vec<SyncOperation>>;
    fn fetch(&self, digest: &str) -> Result<Vec<u8>>;
    fn commit(&self, op: &SyncOperation, bytes: &[u8]) -> Result<()>;
}
#[cfg(test)]
mod tests;
