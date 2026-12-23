use crate::protocol::*;
mod desktop;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signature, VerifyingKey};
use opaque_ke::{
    CredentialFinalization, CredentialRequest, RegistrationRequest, RegistrationUpload,
    ServerLogin, ServerRegistration, ServerSetup,
};
use rand::{Rng, rand_core::UnwrapErr, rngs::SysRng};
use serde_json::{Value as V, json};
use std::cell::Cell;
use worker::*;
type Res<T> = anyhow::Result<T>;
use anyhow::{Context as AnyContext, ensure};
#[event(fetch)]
async fn main(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    if req.method() == Method::Get && req.path() == "/v1/health" {
        return Response::from_json(
            &json!({"service":"mynote-sync","version":env!("CARGO_PKG_VERSION")}),
        );
    }
    if let Some(path) = req.path().strip_prefix("/v1/updates/") {
        if req.method() != Method::Get || !crate::updates::allowed(path) {
            return Response::error("Not found", 404);
        }
        let Ok(bucket) = env.bucket("UPDATES") else {
            return Response::error("Updates unavailable", 503);
        };
        let Some(obj) = bucket.get(format!("desktop/{path}")).execute().await? else {
            return Response::error("Not found", 404);
        };
        let Some(body) = obj.body() else {
            return Response::error("Missing object", 503);
        };
        let mut res = Response::from_stream(body.stream()?)?;
        let headers = res.headers_mut();
        headers.set("X-Content-Type-Options", "nosniff")?;
        if path == "latest.json" {
            headers.set("Content-Type", "application/json")?;
            headers.set("Cache-Control", "no-store")?;
        } else {
            headers.set("Content-Type", "application/octet-stream")?;
            headers.set("Content-Disposition", "attachment")?;
            headers.set("Cache-Control", "public, max-age=3600, immutable")?;
        }
        return Ok(res);
    }
    env.durable_object("COORDINATOR")?
        .get_by_name("owner-v1")?
        .fetch_with_request(req)
        .await
}

fn token() -> String {
    let mut bytes = [0; 32];
    UnwrapErr(SysRng).fill_bytes(&mut bytes);
    B64.encode(bytes)
}
fn now() -> i64 {
    (Date::now().as_millis() / 1000) as i64
}
fn text<'a>(body: &'a V, k: &str) -> Res<&'a str> {
    body[k].as_str().context("field")
}
fn id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn ct_eq(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
fn add_security_headers(mut r: Response) -> Res<Response> {
    let h = r.headers_mut();
    let _ = h.set("X-Content-Type-Options", "nosniff");
    let _ = h.set("Cache-Control", "no-store");
    let _ = h.set("X-Frame-Options", "DENY");
    Ok(r)
}
fn ok(v: V) -> Res<Response> {
    add_security_headers(Response::from_json(&v)?)
}
fn reject(n: u16) -> Res<Response> {
    add_security_headers(Response::error("request denied", n)?)
}
fn reject_rate_limited(retry_after: i64) -> Res<Response> {
    let secs = retry_after.max(1);
    let mut resp = Response::from_json(&json!({
        "error": "rate_limited",
        "retryAfter": secs
    }))?
    .with_status(429);
    let _ = resp.headers_mut().set("Retry-After", &secs.to_string());
    add_security_headers(resp)
}
#[durable_object]
pub struct Coordinator {
    env: Env,
    state: State,
    schema_ready: Cell<bool>,
}
impl DurableObject for Coordinator {
    fn new(state: State, env: Env) -> Self {
        Self {
            env,
            state,
            schema_ready: Cell::new(false),
        }
    }
    async fn fetch(&self, req: Request) -> Result<Response> {
        match self.route(req).await {
            Ok(r) => Ok(r),
            Err(_) => reject(400).map_err(|_| Error::RustError("invalid request".into())),
        }
    }
    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        if let WebSocketIncomingMessage::String(text) = message
            && text.trim() == "ping"
        {
            let _ = ws.send_with_str("pong");
        }
        Ok(())
    }
    async fn websocket_close(
        &self,
        _ws: WebSocket,
        _code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        Ok(())
    }
    async fn websocket_error(&self, _ws: WebSocket, _error: Error) -> Result<()> {
        Ok(())
    }
}
#[derive(serde::Deserialize)]
struct Row {
    v: String,
}
#[derive(serde::Deserialize)]
struct CommitRow {
    seq: i64,
    v: String,
}
impl Coordinator {
    fn sql(&self, q: &str, args: Vec<SqlStorageValue>) -> Res<SqlCursor> {
        Ok(self.state.storage().sql().exec(q, args)?)
    }
    fn get(&self, k: &str) -> Res<V> {
        let rows = self
            .sql(
                "SELECT v FROM kv WHERE k=? AND expires>?",
                vec![k.into(), now().into()],
            )?
            .to_array::<Row>()?;
        match rows.first() {
            Some(r) => Ok(serde_json::from_str(&r.v)?),
            None => Ok(V::Null),
        }
    }
    fn put(&self, k: &str, v: V, ttl: i64) -> Res<()> {
        self.sql(
            "INSERT OR REPLACE INTO kv(k,v,expires) VALUES(?,?,?)",
            vec![k.into(), v.to_string().into(), (now() + ttl).into()],
        )?;
        Ok(())
    }
    fn del(&self, k: &str) -> Res<()> {
        self.sql("DELETE FROM kv WHERE k=?", vec![k.into()])?;
        Ok(())
    }
    fn list(&self, pattern: &str) -> Res<Vec<V>> {
        self.sql(
            "SELECT v FROM kv WHERE k GLOB ? AND expires>? ORDER BY k DESC",
            vec![pattern.into(), now().into()],
        )?
        .to_array::<Row>()?
        .into_iter()
        .map(|r| Ok(serde_json::from_str(&r.v)?))
        .collect()
    }
    fn rate(&self, key: &str, max: i64) -> Res<bool> {
        let k = format!("limit:{key}:{}", now() / 60);
        let count = self.get(&k)?.as_i64().unwrap_or(0);
        if count >= max {
            return Ok(false);
        }
        self.put(&k, json!(count + 1), 120)?;
        Ok(true)
    }
    fn ip_id(ip: &str) -> String {
        if ip.is_empty() {
            "unknown".to_string()
        } else {
            digest(ip.as_bytes())
        }
    }
    fn check_lock(&self, lock_key: &str) -> Res<Option<i64>> {
        let until = self.get(lock_key)?.as_i64().unwrap_or(0);
        let rem = until - now();
        if rem > 0 { Ok(Some(rem)) } else { Ok(None) }
    }
    /// Records an auth/token failure and applies progressive lockout persisted in SQLite `kv`.
    /// IP thresholds: 5→5m, 10→15m, 15+→60m. Account thresholds: 10→15m, 15+→60m.
    fn record_failure(&self, fail_key: &str, lock_key: &str, is_ip: bool) -> Res<Option<i64>> {
        let count = self.get(fail_key)?.as_i64().unwrap_or(0) + 1;
        let lock_secs = if is_ip {
            if count >= 15 {
                Some(3600)
            } else if count >= 10 {
                Some(900)
            } else if count >= 5 {
                Some(300)
            } else {
                None
            }
        } else if count >= 15 {
            Some(3600)
        } else if count >= 10 {
            Some(900)
        } else {
            None
        };
        // Count failures for 15 minutes of unlocked time. Otherwise the
        // 15-minute lock expires together with its own escalation counter.
        self.put(fail_key, json!(count), 900 + lock_secs.unwrap_or(0))?;
        if let Some(secs) = lock_secs {
            self.put(lock_key, json!(now() + secs), secs)?;
        }
        Ok(lock_secs)
    }
    fn clear_failures(&self, fail_key: &str, lock_key: &str) -> Res<()> {
        self.del(fail_key)?;
        self.del(lock_key)?;
        Ok(())
    }
    fn grant(&self, mut d: V) -> Res<Response> {
        let a = token();
        let r = token();
        let device = text(&d, "device")?.to_owned();
        d["access"] = digest(a.as_bytes()).into();
        d["refresh"] = digest(r.as_bytes()).into();
        d["last"] = now().into();
        let expires = now() + 900;
        d["expires"] = expires.into();
        self.put(&format!("device:{device}"), d, 2592000)?;
        ok(json!({"access":a,"refresh":r,"device":device,"expires":expires}))
    }
    fn close_sockets_with_tag(&self, tag: &str, exclude_device: Option<&str>) {
        let exclude = exclude_device.map(|d| format!("d:{d}"));
        for ws in self.state.get_websockets_with_tag(tag) {
            if let Some(ref ex) = exclude
                && self.state.get_tags(&ws).iter().any(|t| t == ex)
            {
                continue;
            }
            let _ = ws.close(Some(1000), Some("session ended"));
        }
    }
    fn notify_vault_change(&self, vault: &str, source_device: &str, seq: i64) {
        let source_tag = format!("d:{source_device}");
        let payload = json!({"type":"changed","seq":seq,"device":source_device}).to_string();
        for ws in self.state.get_websockets_with_tag(&format!("v:{vault}")) {
            if self.state.get_tags(&ws).iter().any(|t| t == &source_tag) {
                continue;
            }
            let _ = ws.send_with_str(&payload);
        }
    }
    fn authenticated(d: &V, auth: &str) -> bool {
        let Some(expected) = d["access"].as_str() else {
            return false;
        };
        ct_eq(expected, &digest(auth.as_bytes())) && d["expires"].as_i64().unwrap_or(0) > now()
    }
    fn account(&self, path: &str, b: &V, ip: &str, auth: &str, device: &str) -> Res<Response> {
        self.sql("DELETE FROM kv WHERE expires<=?", vec![now().into()])?;
        let ip_hash = Self::ip_id(ip);
        let ip_fail = format!("fail:ip:{ip_hash}");
        let ip_lock = format!("lock:ip:{ip_hash}");
        if let Some(rem) = self.check_lock(&ip_lock)? {
            return reject_rate_limited(rem);
        }
        if !self.rate(&format!("auth-ip:{ip_hash}"), 25)? || !self.rate("owner", 80)? {
            return reject_rate_limited(60);
        }
        let owner = self.get("owner")?;
        if path == "/v1/auth/refresh" {
            let d = self.get(&format!("device:{device}"))?;
            let valid = d["refresh"].as_str().is_some_and(|exp| {
                ct_eq(exp, &digest(text(b, "refresh").unwrap_or("").as_bytes()))
            });
            if !valid {
                if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                    return reject_rate_limited(secs);
                }
                return reject(401);
            }
            self.clear_failures(&ip_fail, &ip_lock)?;
            return self.grant(d);
        }
        let user = text(b, "username")?;
        ensure!(!user.is_empty() && user.len() < 100, "user");
        let msg = B64.decode(text(b, "message")?)?;
        let member = path == "/v1/auth/member";
        let scope = if owner["user"] == user || path.ends_with("/bootstrap") {
            String::new()
        } else {
            digest(user.as_bytes())
        };
        let key = if scope.is_empty() {
            "owner".to_string()
        } else {
            format!("member:{scope}")
        };
        let record = self.get(&key)?;
        let home = self.get(&format!("home:{scope}"))?;
        let session = self.get(&format!("device:{device}"))?;
        let sid = session["scope"].as_str().unwrap_or("");
        if member
            || path == "/v1/auth/bootstrap"
            || path == "/v1/auth/password"
            || path == "/v1/auth/reset"
        {
            let resetting = path.ends_with("/reset");
            if member {
                if !Self::authenticated(&session, auth)
                    || !sid.is_empty()
                    || scope.is_empty()
                    || !record.is_null()
                    || user.trim() != user
                {
                    if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                        return reject_rate_limited(secs);
                    }
                    return reject(403);
                }
            } else if path.ends_with("bootstrap") {
                if !record.is_null()
                    || auth.len() < 32
                    || !ct_eq(
                        &digest(auth.as_bytes()),
                        &digest(self.env.secret("BOOTSTRAP")?.to_string().as_bytes()),
                    )
                {
                    if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                        return reject_rate_limited(secs);
                    }
                    return reject(403);
                }
            } else if resetting {
                if !scope.is_empty()
                    || !home.is_null()
                    || record["user"] != user
                    || auth.len() < 32
                    || !ct_eq(
                        &digest(auth.as_bytes()),
                        &digest(self.env.secret("RESET")?.to_string().as_bytes()),
                    )
                    || !self
                        .get(&format!("reset:{}", digest(auth.as_bytes())))?
                        .is_null()
                {
                    if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                        return reject_rate_limited(secs);
                    }
                    return reject(403);
                }
            } else if sid != scope || !Self::authenticated(&session, auth) || record["user"] != user
            {
                if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                    return reject_rate_limited(secs);
                }
                return reject(403);
            }
            let pending = format!("register:{path}:{scope}:{}", digest(auth.as_bytes()));
            if b["finish"] != true {
                let setup = ServerSetup::<Suite>::new(&mut UnwrapErr(SysRng));
                let start = ServerRegistration::start(
                    &setup,
                    RegistrationRequest::deserialize(&msg)?,
                    user.as_bytes(),
                )?;
                self.put(
                    &pending,
                    json!({"user":user,"setup":B64.encode(setup.serialize())}),
                    180,
                )?;
                return ok(json!({"message":B64.encode(start.message.serialize())}));
            }
            let mut setup = self.get(&pending)?;
            ensure!(setup["user"] == user, "registration");
            let reg = ServerRegistration::<Suite>::finish(RegistrationUpload::deserialize(&msg)?);
            setup["file"] = B64.encode(reg.serialize()).into();
            if resetting {
                self.put(
                    &format!("reset:{}", digest(auth.as_bytes())),
                    json!(true),
                    3153600000,
                )?;
                self.sql(
                    "DELETE FROM kv WHERE k GLOB 'device:*' AND coalesce(json_extract(v,'$.scope'),'')=''",
                    vec![],
                )?;
            }
            if let Some(id) = home.as_str() {
                ensure!(path.ends_with("/password"), "already initialized");
                let vkey = format!("vault:{id}");
                let mut info = self.get(&vkey)?;
                let next = &b["home"];
                ensure!(
                    next["public"] == info["public"]
                        && next["header"]["id"] == id
                        && next["header"]["mode"] == info["header"]["mode"]
                        && next["header"]["generation"].as_u64()
                            == info["header"]["generation"]
                                .as_u64()
                                .and_then(|n| n.checked_add(1)),
                    "account data key"
                );
                info["header"] = next["header"].clone();
                // Commit credentials and the rewrapped key in one SQLite statement.
                // A partial password change would permanently strand the cloud data.
                let expiry = now() + 3153600000;
                self.sql(
                    "INSERT OR REPLACE INTO kv(k,v,expires) VALUES(?,?,?),(?,?,?)",
                    vec![
                        vkey.into(),
                        info.to_string().into(),
                        expiry.into(),
                        key.into(),
                        setup.to_string().into(),
                        expiry.into(),
                    ],
                )?;
            } else {
                self.put(&key, setup, 3153600000)?;
            }
            self.del(&pending)?;
            self.sql(
                "DELETE FROM kv WHERE ((k GLOB 'device:*' AND k<>?) OR k GLOB 'login:*') AND coalesce(json_extract(v,'$.scope'),'')=?",
                vec![format!("device:{device}").into(), scope.clone().into()],
            )?;
            self.close_sockets_with_tag(&format!("s:{scope}"), Some(device));
            return ok(json!({}));
        }
        let acct_fail = format!("fail:acct:{scope}");
        let acct_lock = format!("lock:acct:{scope}");
        if let Some(rem) = self.check_lock(&acct_lock)? {
            return reject_rate_limited(rem);
        }
        if record["user"] != user {
            if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                return reject_rate_limited(secs);
            }
            return reject(401);
        }
        if path == "/v1/auth/login/start" {
            if !self.rate(&format!("login-ip:{ip_hash}"), 10)? || !self.rate("login", 12)? {
                return reject_rate_limited(60);
            }
            let setup = ServerSetup::<Suite>::deserialize(&B64.decode(text(&record, "setup")?)?)?;
            let file = ServerRegistration::deserialize(&B64.decode(text(&record, "file")?)?)?;
            let start = ServerLogin::start(
                &mut UnwrapErr(SysRng),
                &setup,
                Some(file),
                CredentialRequest::deserialize(&msg)?,
                user.as_bytes(),
                Default::default(),
            )?;
            let ticket = token();
            self.put(
                &format!("login:{ticket}"),
                json!({"state":B64.encode(start.state.serialize()),"scope":scope}),
                90,
            )?;
            return ok(json!({"message":B64.encode(start.message.serialize()),"ticket":ticket}));
        }
        ensure!(path == "/v1/auth/login/finish", "login");
        let k = format!("login:{}", text(b, "ticket")?);
        let state = self.get(&k)?;
        self.del(&k)?;
        ensure!(state["scope"] == scope, "wrong account");
        let login = ServerLogin::<Suite>::deserialize(&B64.decode(text(&state, "state")?)?)?;
        if login
            .finish(
                CredentialFinalization::deserialize(&msg)?,
                Default::default(),
            )
            .is_err()
        {
            let ip_locked = self.record_failure(&ip_fail, &ip_lock, true)?;
            let acct_locked = self.record_failure(&acct_fail, &acct_lock, false)?;
            if let Some(secs) = ip_locked.or(acct_locked) {
                return reject_rate_limited(secs);
            }
            return reject(401);
        }
        self.clear_failures(&ip_fail, &ip_lock)?;
        self.clear_failures(&acct_fail, &acct_lock)?;
        let name = text(b, "name")?;
        ensure!(name.len() < 160, "name");
        self.grant(json!({"device":token(),"name":name,"created":now(),"scope":scope}))
    }
    fn ensure_schema(&self) -> Res<()> {
        if self.schema_ready.get() {
            return Ok(());
        }
        self.sql("CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY,v TEXT NOT NULL,expires INTEGER NOT NULL)",vec![])?;
        self.sql("CREATE INDEX IF NOT EXISTS expiry ON kv(expires)", vec![])?;
        self.sql("CREATE TABLE IF NOT EXISTS changes(seq INTEGER PRIMARY KEY AUTOINCREMENT,vault TEXT,obj TEXT,op TEXT,rev INTEGER,v TEXT,ts INTEGER, UNIQUE(vault,obj,rev), UNIQUE(vault,op))",vec![])?;
        self.sql(
            "CREATE INDEX IF NOT EXISTS changelog ON changes(vault,seq)",
            vec![],
        )?;
        self.schema_ready.set(true);
        Ok(())
    }
    async fn route(&self, mut req: Request) -> Res<Response> {
        self.ensure_schema()?;
        let method = req.method();
        let path = req.path();
        let auth = req.headers().get("Authorization")?.unwrap_or_default();
        let auth = auth.strip_prefix("Bearer ").unwrap_or("");
        let device = req.headers().get("X-Device")?.unwrap_or_default();
        let ip = req.headers().get("CF-Connecting-IP")?.unwrap_or_default();
        let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
        let binary =
            method == Method::Put && matches!(parts.get(3), Some(&"objects") | Some(&"backups"));
        let len = req
            .headers()
            .get("content-length")?
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if len == 0 && matches!(method, Method::Put | Method::Post) {
            return reject(411);
        }
        let capture = method == Method::Post && path == "/v1/notes";
        if len
            > if binary {
                32 * 1024 * 1024
            } else if capture {
                704 * 1024
            } else {
                65536
            }
        {
            return reject(413);
        }
        let b: V = if !binary && matches!(method, Method::Post | Method::Put) {
            req.json().await?
        } else {
            V::Null
        };
        if capture {
            return self.capture(&b, auth, &ip);
        }
        if method == Method::Post && path.starts_with("/v1/auth/") && !path.ends_with("/logout") {
            return self.account(&path, &b, &ip, auth, &device);
        }
        let dev = format!("device:{device}");
        let mut last = self.get(&dev)?;
        if !Self::authenticated(&last, auth) {
            // A failed login behind a shared NAT should not block the sync
            // traffic of other devices with valid, established sessions.
            let ip_hash = Self::ip_id(&ip);
            let ip_fail = format!("fail:ip:{ip_hash}");
            let ip_lock = format!("lock:ip:{ip_hash}");
            if let Some(rem) = self.check_lock(&ip_lock)? {
                return reject_rate_limited(rem);
            }
            if let Some(secs) = self.record_failure(&ip_fail, &ip_lock, true)? {
                return reject_rate_limited(secs);
            }
            return reject(401);
        }
        if !self.rate(&format!("sync:{device}"), 2400)? {
            return reject_rate_limited(60);
        }
        if last["last"].as_i64().unwrap_or_default() + 60 < now() {
            last["last"] = now().into();
            self.sql(
                "UPDATE kv SET v=? WHERE k=?",
                vec![last.to_string().into(), dev.clone().into()],
            )?;
        }
        let scope = last["scope"].as_str().unwrap_or("");
        let owns = |value: &V| value["scope"].as_str().unwrap_or("") == scope;
        let home_key = format!("home:{scope}");
        let home = self.get(&home_key)?;
        match (method.clone(), parts.as_slice()) {
            (Method::Get, ["v1", "home"]) => {
                let mut header = V::Null;
                if let Some(id) = home.as_str() {
                    let info = self.get(&format!("vault:{id}"))?;
                    ensure!(owns(&info) && info["header"]["id"] == id, "home");
                    header = info["header"].clone();
                    // Only a login requests a challenge. Reuse the existing one-time
                    // proof and grant path; reading /home alone never grants access.
                    if req
                        .url()?
                        .query_pairs()
                        .any(|(key, value)| key == "join" && value == "1")
                    {
                        let nonce = token();
                        self.put(&format!("join:{device}:{id}"), json!(nonce), 120)?;
                        return ok(json!({"header":header,"owner":scope.is_empty(),"nonce":nonce}));
                    }
                }
                return ok(json!({"header":header,"owner":scope.is_empty()}));
            }
            (Method::Post, ["v1", "auth", "logout"]) => {
                self.del(&dev)?;
                self.close_sockets_with_tag(&format!("d:{device}"), None);
                return ok(json!({}));
            }
            (Method::Get, ["v1", "devices"]) => {
                let mut devices = self.list("device:*")?;
                devices.retain(owns);
                for d in &mut devices {
                    d.as_object_mut().unwrap().retain(|k, _| {
                        matches!(k.as_str(), "device" | "name" | "last" | "created")
                    });
                }
                return ok(json!(devices));
            }
            (Method::Delete, ["v1", "devices", other]) => {
                if *other == "others" {
                    self.sql(
                        "DELETE FROM kv WHERE k GLOB 'device:*' AND k<>? AND coalesce(json_extract(v,'$.scope'),'')=?",
                        vec![dev.into(),scope.into()],
                    )?;
                    self.close_sockets_with_tag(&format!("s:{scope}"), Some(&device));
                } else {
                    let target = format!("device:{other}");
                    if !owns(&self.get(&target)?) {
                        return reject(403);
                    }
                    self.del(&target)?;
                    self.close_sockets_with_tag(&format!("d:{other}"), None);
                }
                return ok(json!({}));
            }
            (Method::Put, ["v1", "devices", other]) => {
                if *other != device {
                    return reject(403);
                }
                let key = format!("device:{other}");
                let mut d = self.get(&key)?;
                ensure!(d.is_object() && text(&b, "name")?.len() < 160, "device");
                d["name"] = b["name"].clone();
                self.put(&key, d, 2592000)?;
                return ok(json!({}));
            }
            (Method::Get, ["v1", "vaults"]) => {
                let mut list = self.list("vault:*")?;
                list.retain(|v| owns(v) && v["header"]["id"] != home);
                return ok(json!(list));
            }
            (Method::Post, ["v1", "vaults" | "home"]) => {
                let primary = path == "/v1/home";
                if primary && !home.is_null() {
                    return reject(409);
                }
                let v = text(&b["header"], "id")?;
                ensure!(
                    id(v) && self.get(&format!("vault:{v}"))?.is_null(),
                    "duplicate vault"
                );
                ensure!(
                    B64.decode(text(&b, "public")?)?.len() == 32
                        && b["header"]["format"] == 1
                        && b["header"]["version"] == 1,
                    "public"
                );
                let mut info = b.clone();
                info["scope"] = json!(scope);
                let vkey = format!("vault:{v}");
                if primary {
                    let expiry = now() + 3153600000;
                    self.sql(
                        "INSERT INTO kv(k,v,expires) VALUES(?,?,?),(?,?,?)",
                        vec![
                            vkey.into(),
                            info.to_string().into(),
                            expiry.into(),
                            home_key.into(),
                            json!(v).to_string().into(),
                            expiry.into(),
                        ],
                    )?;
                } else {
                    self.put(&vkey, info, 3153600000)?;
                }
                return ok(json!({}));
            }
            _ => (),
        }
        let ["v1", "vaults", vault, action, rest @ ..] = parts.as_slice() else {
            return reject(404);
        };
        let v = *vault;
        ensure!(id(v), "vault");
        let info = self.get(&format!("vault:{v}"))?;
        if info.is_null() || !owns(&info) {
            return reject(404);
        }
        let join = format!("join:{device}:{v}");
        let access = format!("grant:{device}:{v}");
        if *action == "keys" && method == Method::Get {
            let n = token();
            self.put(&join, json!(n), 120)?;
            return ok(json!({"header":info["header"],"nonce":n}));
        }
        if *action == "join" && method == Method::Post {
            let n = self.get(&join)?;
            self.del(&join)?;
            let vk = VerifyingKey::from_bytes(
                &B64.decode(text(&info, "public")?)?.as_slice().try_into()?,
            )?;
            let sig = Signature::from_slice(&B64.decode(text(&b, "signature")?)?)?;
            vk.verify_strict(
                challenge(v, &device, n.as_str().context("nonce")?).as_bytes(),
                &sig,
            )?;
            self.put(&access, info["public"].clone(), 3153600000)?;
            return ok(json!({}));
        }
        if self.get(&access)? != info["public"] {
            return reject(403);
        }
        if matches!(*action, "desktop" | "captured" | "quarantine") {
            if home != v || !rest.is_empty() {
                return reject(403);
            }
            return self.desktop(v, action, method, &b, &device);
        }
        if *action == "events" && method == Method::Get {
            let is_ws = req
                .headers()
                .get("Upgrade")?
                .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
            if !is_ws {
                return reject(426);
            }
            if let Ok(pair_resp) = WebSocketRequestResponsePair::new("ping", "pong") {
                self.state.set_websocket_auto_response(&pair_resp);
            }
            let pair = WebSocketPair::new()?;
            let vault_tag = format!("v:{v}");
            let dev_tag = format!("d:{device}");
            let scope_tag = format!("s:{scope}");
            self.state
                .accept_websocket_with_tags(&pair.server, &[&vault_tag, &dev_tag, &scope_tag]);
            return Ok(Response::from_websocket(pair.client)?);
        }

        let bucket = self.env.bucket(if *action == "backups" {
            "BACKUPS"
        } else {
            "SYNC"
        })?;
        let item = rest.first().copied().unwrap_or("");
        match (*action, method) {
            ("keys", Method::Put) => {
                ensure!(
                    b["header"]["id"] == v
                        && b["header"]["mode"] == info["header"]["mode"]
                        && b["public"] == info["public"],
                    "key mismatch"
                );
                if home == v {
                    return reject(403);
                }
                let mut updated = b;
                updated["scope"] = json!(scope);
                self.put(&format!("vault:{v}"), updated, 3153600000)?;
                ok(json!({}))
            }
            ("objects" | "backups", m) => {
                let backup = *action == "backups";
                if backup && m == Method::Get && item.is_empty() {
                    return ok(json!(self.list(&format!("backup:{v}:*"))?));
                }
                ensure!(
                    if backup {
                        item.starts_with("mynote-backup-")
                            && item.ends_with(".mnbak")
                            && item.len() < 80
                            && item
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
                    } else {
                        item.len() == 64 && item.bytes().all(|b| b.is_ascii_hexdigit())
                    },
                    "object"
                );
                let key = format!("v1/{v}/{action}/{item}");
                match m {
                    Method::Put => {
                        ensure!(len > 0, "size");
                        let data = req.bytes().await?;
                        ensure!(
                            data.len() as u64 == len
                                && if backup {
                                    data.starts_with(b"MyNoteBackup\x01")
                                } else {
                                    digest(&data) == item
                                },
                            "hash"
                        );
                        if backup && !self.get(&format!("backup:{v}:{item}"))?.is_null() {
                            return reject(409);
                        }
                        let stored = bucket
                            .put(&key, data)
                            .only_if(Conditional {
                                etag_does_not_match: Some("*".into()),
                                ..Default::default()
                            })
                            .execute()
                            .await?;
                        if backup {
                            // A failed conditional PUT may safely deduplicate a
                            // content-addressed blob, but not a named snapshot.
                            if stored.is_none() {
                                return reject(409);
                            }
                            self.put(
                                &format!("backup:{v}:{item}"),
                                json!({"name":item,"sizeBytes":len,"modifiedMs":now()*1000}),
                                3153600000,
                            )?;
                        }
                        ok(json!({}))
                    }
                    Method::Get => {
                        let Some(obj) = bucket.get(&key).execute().await? else {
                            return reject(404);
                        };
                        let stream = obj.body().context("body")?.stream()?;
                        add_security_headers(Response::from_stream(stream)?)
                    }
                    Method::Delete if backup => {
                        bucket.delete(&key).await?;
                        self.del(&format!("backup:{v}:{item}"))?;
                        ok(json!({}))
                    }
                    _ => reject(405),
                }
            }
            ("commit", Method::Post) => {
                let mut op: SyncOperation = serde_json::from_value(b)?;
                ensure!(
                    id(&op.object)
                        && id(&op.op)
                        && (0..i64::MAX).contains(&op.base)
                        && op.digest.len() == 64
                        && op.digest.bytes().all(|b| b.is_ascii_hexdigit())
                        && info["header"]["version"] == op.key_version,
                    "op"
                );
                ensure!(
                    bucket
                        .head(format!("v1/{v}/objects/{}", op.digest))
                        .await?
                        .is_some(),
                    "missing blob"
                );
                if !Self::authenticated(&self.get(&dev)?, auth)
                    || self.get(&access)? != info["public"]
                {
                    return reject(403);
                }
                op.device = device;
                op.seq = 0;
                // Single conditional INSERT is the linearization point after the R2 await.
                self.sql("INSERT OR IGNORE INTO changes(vault,obj,op,rev,v,ts) SELECT ?,?,?,?,?,? WHERE COALESCE((SELECT MAX(rev) FROM changes WHERE vault=? AND obj=?),0)=?",
                vec![v.into(),op.object.clone().into(),op.op.clone().into(),(op.base+1).into(),serde_json::to_string(&op)?.into(),now().into(),v.into(),op.object.clone().into(),op.base.into()])?;
                let rows = self
                    .sql(
                        "SELECT seq, v FROM changes WHERE vault=? AND op=?",
                        vec![v.into(), op.op.clone().into()],
                    )?
                    .to_array::<CommitRow>()?;
                let expected = serde_json::to_string(&op).unwrap_or_default();
                let Some(committed) = rows.first().filter(|r| r.v == expected) else {
                    return reject(409);
                };
                self.notify_vault_change(v, &op.device, committed.seq);
                ok(json!({"seq": committed.seq}))
            }
            ("changes" | "history" | "snapshot", Method::Get) => {
                let after = req
                    .url()?
                    .query_pairs()
                    .find(|(k, _)| k == "after")
                    .and_then(|(_, s)| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let mut q =
                    "SELECT json_set(v,'$.seq',seq) AS v FROM changes c WHERE vault=? AND seq>?"
                        .to_owned();
                let mut args = vec![v.into(), after.into()];
                if *action == "history" {
                    q.push_str(" AND obj=?");
                    args.push(item.into());
                }
                if *action == "snapshot" {
                    q.push_str(" AND rev=(SELECT MAX(rev) FROM changes x WHERE x.vault=c.vault AND x.obj=c.obj)");
                }
                q.push_str(" ORDER BY seq LIMIT 200");
                let rows = self.sql(&q, args)?.to_array::<Row>()?;
                let data = rows
                    .iter()
                    .map(|r| serde_json::from_str::<V>(&r.v))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                ok(json!(data))
            }
            _ => reject(404),
        }
    }
}
