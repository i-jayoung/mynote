pub mod client;
pub mod engine;
pub mod merge;
pub mod protocol;
pub mod realtime;
use anyhow::Result;
pub use engine::SyncEngine;
use protocol::SyncOperation;
pub trait Remote {
    fn changes(&self, after: i64, snapshot: bool) -> Result<Vec<SyncOperation>>;
    fn fetch(&self, digest: &str) -> Result<Vec<u8>>;
    /// Return ciphertext in request order. Non-network remotes can stay serial.
    fn fetch_batch(&self, digests: &[&str]) -> Result<Vec<Vec<u8>>> {
        digests.iter().map(|hash| self.fetch(hash)).collect()
    }
    fn commit(&self, op: &SyncOperation, bytes: &[u8]) -> Result<()>;
}
#[cfg(test)]
mod tests;
