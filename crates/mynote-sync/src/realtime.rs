//! Real-time WebSocket push listener for instant cross-device sync wakeups.
//!
//! Connects to `wss://<server>/v1/vaults/{vault_id}/events` with Bearer auth.
//! Falls back gracefully to compatibility polling mode when talking to an older
//! server that does not yet expose the `/events` WebSocket endpoint (HTTP 404).

use crate::client::CloudClient;
use std::io::ErrorKind;
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use tungstenite::{
    Error as WsError, Message, WebSocket,
    client::IntoClientRequest,
    http::{HeaderValue, StatusCode},
    stream::MaybeTlsStream,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealtimeState {
    Disconnected = 0,
    Connected = 1,
    Unsupported = 2,
}

impl RealtimeState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Connected,
            2 => Self::Unsupported,
            _ => Self::Disconnected,
        }
    }
}

#[derive(Debug, Clone)]
pub enum RealtimeSignal {
    Connected,
    RemoteChanged,
}

pub struct RealtimeHandle {
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    pub rx: mpsc::Receiver<RealtimeSignal>,
    pub vault_id: String,
    pub server: String,
}

impl RealtimeHandle {
    pub fn state(&self) -> RealtimeState {
        RealtimeState::from_u8(self.state.load(Ordering::Acquire))
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for RealtimeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn set_stream_timeout(ws: &WebSocket<MaybeTlsStream<TcpStream>>, timeout: Duration) {
    match ws.get_ref() {
        MaybeTlsStream::Plain(tcp) => {
            let _ = tcp.set_read_timeout(Some(timeout));
            let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
        }
        MaybeTlsStream::Rustls(tls) => {
            let _ = tls.get_ref().set_read_timeout(Some(timeout));
            let _ = tls
                .get_ref()
                .set_write_timeout(Some(Duration::from_secs(10)));
        }
        _ => {}
    }
}

fn is_timeout_error(err: &WsError) -> bool {
    matches!(
        err,
        WsError::Io(io_err)
            if matches!(io_err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
    )
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < total {
        if stop.load(Ordering::Acquire) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    stop.load(Ordering::Acquire)
}

fn reconnect_delay(backoff_secs: u64, lifetime: Duration) -> u64 {
    if lifetime >= Duration::from_secs(30) {
        1
    } else {
        backoff_secs
    }
}

/// Spawns a background WebSocket listener for a cloud vault.
/// Dropping the returned `RealtimeHandle` cleanly stops the background thread.
pub fn spawn_realtime_listener(server: String, vault_id: String) -> RealtimeHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let state = Arc::new(AtomicU8::new(RealtimeState::Disconnected as u8));
    // One event requests a pull of all outstanding changes, even during bursts.
    let (tx, rx) = mpsc::sync_channel(1);

    let stop_bg = stop.clone();
    let state_bg = state.clone();
    let server_bg = server.clone();
    let vault_bg = vault_id.clone();

    std::thread::spawn(move || {
        let mut backoff_secs: u64 = 1;

        while !stop_bg.load(Ordering::Acquire) {
            let client = match CloudClient::resume(&server_bg) {
                Ok(c) => c,
                Err(_) => {
                    state_bg.store(RealtimeState::Disconnected as u8, Ordering::Release);
                    if sleep_interruptible(&stop_bg, Duration::from_secs(backoff_secs)) {
                        break;
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            };

            let Ok((ws_url, access, device)) = client.ws_endpoint(&vault_bg) else {
                break;
            };

            let mut request = match ws_url.into_client_request() {
                Ok(r) => r,
                Err(_) => break,
            };
            if let Ok(auth) = HeaderValue::from_str(&format!("Bearer {access}")) {
                request.headers_mut().insert("Authorization", auth);
            }
            if let Ok(dev) = HeaderValue::from_str(&device) {
                request.headers_mut().insert("X-Device", dev);
            }

            // As with the HTTP client, never forward a bearer token via redirects.
            match tungstenite::client::connect_with_config(request, None, 0) {
                Ok((mut socket, _resp)) => {
                    set_stream_timeout(&socket, Duration::from_millis(500));
                    state_bg.store(RealtimeState::Connected as u8, Ordering::Release);
                    let connected_at = Instant::now();
                    // Catch up after a handshake without reporting an actual remote edit.
                    let _ = tx.try_send(RealtimeSignal::Connected);

                    // Zero-cost NAT keepalive (handled by Cloudflare Hibernation auto-response
                    // without waking the Durable Object). No forced 12-minute disconnects or
                    // frequent heartbeats: stays quietly connected until cloud pushes a change.
                    let mut last_keepalive = Instant::now();
                    let mut awaiting_pong = false;

                    while !stop_bg.load(Ordering::Acquire) {
                        if awaiting_pong && last_keepalive.elapsed() >= Duration::from_secs(20) {
                            break;
                        }
                        if !awaiting_pong && last_keepalive.elapsed() >= Duration::from_secs(180) {
                            if socket.send(Message::Text("ping".into())).is_err() {
                                break;
                            }
                            last_keepalive = Instant::now();
                            awaiting_pong = true;
                        }
                        match socket.read() {
                            Ok(Message::Text(text)) => {
                                last_keepalive = Instant::now();
                                awaiting_pong = false;
                                let s = text.as_str();
                                if s == "pong" {
                                    continue;
                                }
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(s) {
                                    let is_self = v["device"].as_str() == Some(device.as_str());
                                    if v["type"].as_str() == Some("changed") && !is_self {
                                        let _ = tx.try_send(RealtimeSignal::RemoteChanged);
                                    }
                                }
                            }
                            Ok(Message::Ping(payload)) => {
                                last_keepalive = Instant::now();
                                awaiting_pong = false;
                                let _ = socket.send(Message::Pong(payload));
                            }
                            Ok(Message::Close(_)) => break,
                            Ok(_) => {}
                            Err(ref e) if is_timeout_error(e) => continue,
                            Err(_) => break,
                        }
                    }

                    state_bg.store(RealtimeState::Disconnected as u8, Ordering::Release);
                    if stop_bg.load(Ordering::Acquire) {
                        let _ = socket.close(None);
                        break;
                    }
                    // A proxy may accept the upgrade and immediately drop the socket.
                    // Back off those sessions just like a failed handshake.
                    backoff_secs = reconnect_delay(backoff_secs, connected_at.elapsed());
                    if sleep_interruptible(&stop_bg, Duration::from_secs(backoff_secs)) {
                        break;
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                }
                Err(WsError::Http(resp))
                    if matches!(
                        resp.status(),
                        StatusCode::NOT_FOUND
                            | StatusCode::UPGRADE_REQUIRED
                            | StatusCode::METHOD_NOT_ALLOWED
                            | StatusCode::NOT_IMPLEMENTED
                    ) =>
                {
                    // Older server without WebSocket /events endpoint: stay quiet and let
                    // adaptive polling handle sync; re-probe infrequently in case server upgrades.
                    state_bg.store(RealtimeState::Unsupported as u8, Ordering::Release);
                    if sleep_interruptible(&stop_bg, Duration::from_secs(600)) {
                        break;
                    }
                }
                Err(WsError::Http(resp))
                    if matches!(
                        resp.status(),
                        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                    ) =>
                {
                    state_bg.store(RealtimeState::Disconnected as u8, Ordering::Release);
                    if sleep_interruptible(&stop_bg, Duration::from_secs(15)) {
                        break;
                    }
                }
                Err(_) => {
                    state_bg.store(RealtimeState::Disconnected as u8, Ordering::Release);
                    if sleep_interruptible(&stop_bg, Duration::from_secs(backoff_secs)) {
                        break;
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                }
            }
        }
    });

    RealtimeHandle {
        stop,
        state,
        rx,
        vault_id,
        server,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_connections_preserve_backoff_until_stable() {
        assert_eq!(reconnect_delay(16, Duration::from_millis(300)), 16);
        assert_eq!(reconnect_delay(30, Duration::from_secs(29)), 30);
        assert_eq!(reconnect_delay(30, Duration::from_secs(30)), 1);
    }
}
