use crate::protocol::*;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::Signer;
use mynote_core::{
    RemoteBackupItem,
    backup::BackupProvider,
    credentials,
    key_manager::{Header, KeyManager, valid_id},
};
use opaque_ke::*;
use rand::{rand_core::UnwrapErr, rngs::SysRng};
use reqwest::{
    Method, Url,
    blocking::{Client, Response},
};
use serde_json::{Value as V, json};
use std::{
    fmt,
    io::Read,
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;
const MAX_BLOB_BYTES: u64 = 32 * 1024 * 1024;

/// Returned when the sync server rejects a commit with HTTP 409 Conflict.
#[derive(Debug, Clone, Copy)]
pub struct ConflictError;

impl fmt::Display for ConflictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("同步版本冲突，将重新拉取")
    }
}

impl std::error::Error for ConflictError {}

pub fn is_conflict_error(err: &anyhow::Error) -> bool {
    err.downcast_ref::<ConflictError>().is_some()
}

static SHARED_HTTP: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(4)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("build shared sync http client")
});

pub struct CloudClient {
    base: String,
    client: Client,
    session: Session,
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn response(r: Response) -> Result<Response> {
    match r.status().as_u16() {
        200..=299 => Ok(r),
        401 => anyhow::bail!("需要重新登录"),
        403 => anyhow::bail!("设备未授权或主密码已更改"),
        409 => Err(ConflictError.into()),
        429 => {
            let header_wait = r
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            let wait = header_wait.or_else(|| {
                serde_json::from_reader::<_, V>(r.take(4096))
                    .ok()
                    .and_then(|v| v["retryAfter"].as_u64())
            });
            if let Some(secs) = wait {
                if secs >= 60 {
                    let mins = secs.div_ceil(60);
                    anyhow::bail!("请求过于频繁，请约 {mins} 分钟后再试");
                }
                anyhow::bail!("请求过于频繁，请 {secs} 秒后再试");
            }
            anyhow::bail!("请求过于频繁，请稍后重试")
        }
        s => anyhow::bail!("同步服务器返回 {s}"),
    }
}
impl CloudClient {
    fn new(endpoint: &str) -> Result<Self> {
        let url = Url::parse(endpoint.trim())?;
        ensure!(
            url.host().is_some()
                && (url.scheme() == "https"
                    || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "请输入 HTTPS 服务根地址"
        );
        Ok(Self {
            base: format!("{}v1", url),
            client: SHARED_HTTP.clone(),
            session: Session {
                device: String::new(),
                access: String::new(),
                refresh: String::new(),
                expires: 0,
            },
        })
    }
    pub fn device(&self) -> &str {
        &self.session.device
    }
    pub fn ws_endpoint(&self, vault_id: &str) -> Result<(String, String, String)> {
        ensure!(valid_id(vault_id), "未关联同步库");
        let ws_base = if let Some(rest) = self.base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = self.base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            anyhow::bail!("同步地址无效");
        };
        Ok((
            format!("{ws_base}/vaults/{vault_id}/events"),
            self.session.access.clone(),
            self.session.device.clone(),
        ))
    }
    fn slot(&self) -> String {
        format!("sync-{}", digest(self.base.as_bytes()))
    }
    pub fn resume(url: &str) -> Result<Self> {
        static LOCK: Mutex<()> = Mutex::new(());
        let _guard = LOCK.lock().unwrap();
        let mut c = Self::new(url)?;
        c.session = serde_json::from_slice(&credentials::load(&c.slot()).context("请先登录")?)
            .context("需要重新登录")?;
        if c.session.expires < now() + 120 {
            let v = c.post("/auth/refresh", json!({"refresh":c.session.refresh}))?;
            c.install(v)?;
        }
        Ok(c)
    }
    fn install(&mut self, v: V) -> Result<()> {
        self.session = serde_json::from_value(v)?;
        self.persist()
    }
    pub fn persist(&self) -> Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        credentials::store(
            &self.slot(),
            &Zeroizing::new(serde_json::to_vec(&self.session)?),
        )
    }
    fn send(&self, m: Method, path: &str) -> reqwest::blocking::RequestBuilder {
        self.client
            .request(m, format!("{}{path}", self.base))
            .bearer_auth(&self.session.access)
            .header("X-Device", &self.session.device)
    }
    fn post(&self, p: &str, v: V) -> Result<V> {
        Ok(response(self.send(Method::POST, p).json(&v).send()?)?.json()?)
    }
    fn get(&self, p: &str) -> Result<V> {
        Ok(response(self.send(Method::GET, p).send()?)?.json()?)
    }
    pub fn login(
        url: &str,
        user: &str,
        password: &str,
        bootstrap: &str,
        name: &str,
    ) -> Result<Self> {
        let (c, _) = Self::authenticate(url, user, password, bootstrap, name)?;
        c.persist()?;
        Ok(c)
    }
    fn authenticate(
        url: &str,
        user: &str,
        password: &str,
        bootstrap: &str,
        name: &str,
    ) -> Result<(Self, Zeroizing<String>)> {
        let mut c = Self::new(url)?;
        if !bootstrap.is_empty() {
            let (path, secret) = if let Some(reset) = bootstrap.strip_prefix("reset:") {
                ("/auth/reset", reset)
            } else {
                ("/auth/bootstrap", bootstrap)
            };
            c.session.access = secret.into();
            c.register(path, user, password)?;
            c.session.access.clear();
        }
        let start = ClientLogin::<Suite>::start(&mut UnwrapErr(SysRng), password.as_bytes())?;
        let r = c.post(
            "/auth/login/start",
            json!({"username":user,"message":B64.encode(start.message.serialize())}),
        )?;
        let finish = start
            .state
            .finish(
                &mut UnwrapErr(SysRng),
                password.as_bytes(),
                CredentialResponse::deserialize(
                    &B64.decode(r["message"].as_str().context("登录响应无效")?)?,
                )?,
                Default::default(),
            )
            .context("账号密码错误")?;
        let v=c.post("/auth/login/finish",json!({"username":user,"ticket":r["ticket"],"message":B64.encode(finish.message.serialize()),"name":name}))?;
        c.session = serde_json::from_value(v)?;
        Ok((c, Zeroizing::new(B64.encode(finish.export_key))))
    }
    fn register(&self, path: &str, user: &str, password: &str) -> Result<()> {
        self.register_with_home(path, user, password, None)
            .map(|_| ())
    }
    fn register_with_home(
        &self,
        path: &str,
        user: &str,
        password: &str,
        mut keys: Option<&mut KeyManager>,
    ) -> Result<Zeroizing<String>> {
        ensure!(password.chars().count() >= 10, "账号密码至少 10 个字符");
        let start =
            ClientRegistration::<Suite>::start(&mut UnwrapErr(SysRng), password.as_bytes())?;
        let r = self.post(
            path,
            json!({"username":user,"message":B64.encode(start.message.serialize())}),
        )?;
        let finish = start.state.finish(
            &mut UnwrapErr(SysRng),
            password.as_bytes(),
            RegistrationResponse::deserialize(
                &B64.decode(r["message"].as_str().context("初始化响应无效")?)?,
            )?,
            Default::default(),
        )?;
        let secret = Zeroizing::new(B64.encode(finish.export_key));
        let mut body =
            json!({"username":user,"finish":true,"message":B64.encode(finish.message.serialize())});
        if let Some(keys) = keys.as_mut() {
            keys.change_password(&secret)?;
            body["home"] = Self::envelope(keys);
        }
        self.post(path, body)?;
        Ok(secret)
    }
    pub fn create_member(&self, user: &str, password: &str) -> Result<()> {
        ensure!(
            !user.is_empty() && user.trim() == user && user.len() < 100,
            "请填写新账号的用户名"
        );
        self.register("/auth/member", user, password)
    }
    pub fn confirm_password(&self, url: &str, user: &str, password: &str) -> Result<()> {
        let (proof, _) = Self::authenticate(url, user, password, "", "验证当前密码")
            .context("当前密码验证失败")?;
        proof.end_session()
    }
    pub fn change_home_password(
        &self,
        user: &str,
        password: &str,
        k: &mut KeyManager,
    ) -> Result<Zeroizing<String>> {
        self.register_with_home("/auth/password", user, password, Some(k))
    }
    pub fn home(&self) -> Result<(Option<Header>, bool)> {
        let v = self.get("/home")?;
        Ok((
            serde_json::from_value(v["header"].clone())?,
            v["owner"].as_bool().context("无效的账号信息")?,
        ))
    }
    pub fn sign_in(
        url: &str,
        user: &str,
        password: &str,
        name: &str,
    ) -> Result<(Self, KeyManager, Zeroizing<String>, bool)> {
        let (cl, secret) = Self::authenticate(url, user, password, "", name).map_err(|e| {
            if matches!(e.to_string().as_str(), "需要重新登录" | "账号密码错误") {
                anyhow::anyhow!("用户名或密码不正确")
            } else {
                e
            }
        })?;
        let open = || -> Result<(KeyManager, bool)> {
            let home = cl.get("/home?join=1")?;
            let existing: Option<Header> = serde_json::from_value(home["header"].clone())?;
            let owner = home["owner"].as_bool().context("无效的账号信息")?;
            let keys = if let Some(h) = existing {
                h.unlock(&secret)?
            } else {
                let (candidate, _) =
                    KeyManager::create(mynote_core::key_manager::VaultMode::Secure, &secret)?;
                // Another computer may complete the first sign-in before our POST.
                if let Err(e) = cl.post("/home", Self::envelope(&candidate)) {
                    if let Some(h) = cl.home()?.0 {
                        h.unlock(&secret)?
                    } else {
                        return Err(e);
                    }
                } else {
                    candidate
                }
            };
            if let Some(nonce) = home["nonce"].as_str() {
                cl.prove_join(&keys, nonce)?;
            } else {
                // Older Workers and newly created accounts still use /keys.
                cl.join(&keys)?;
            }
            Ok((keys, owner))
        };
        match open() {
            Ok((k, owner)) => Ok((cl, k, secret, owner)),
            Err(e) => {
                let _ = cl.end_session();
                Err(e)
            }
        }
    }
    pub fn change_password(&self, user: &str, password: &str) -> Result<()> {
        self.register("/auth/password", user, password)
    }
    pub fn devices(&self) -> Result<Vec<V>> {
        Ok(serde_json::from_value(self.get("/devices")?)?)
    }
    pub fn revoke(&self, device: &str) -> Result<()> {
        ensure!(
            device
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
            "设备编号无效"
        );
        response(
            self.send(Method::DELETE, &format!("/devices/{device}"))
                .send()?,
        )?;
        Ok(())
    }
    pub fn rename(&self, name: &str) -> Result<()> {
        response(
            self.send(Method::PUT, &format!("/devices/{}", self.device()))
                .json(&json!({"name":name}))
                .send()?,
        )?;
        Ok(())
    }
    pub fn logout(&self) -> Result<()> {
        self.end_session()?;
        self.forget()
    }
    pub fn forget_url(url: &str) -> Result<()> {
        Self::new(url)?.forget()
    }
    pub fn forget(&self) -> Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        credentials::store(&self.slot(), b"null")
    }
    pub fn end_session(&self) -> Result<()> {
        self.post("/auth/logout", json!({})).map(|_| ())
    }
    pub fn vaults(&self) -> Result<Vec<Header>> {
        let v = self.get("/vaults")?;
        v.as_array()
            .context("无效列表")?
            .iter()
            .map(|v| Ok(serde_json::from_value(v["header"].clone())?))
            .collect()
    }
    pub fn envelope(k: &KeyManager) -> V {
        json!({"header":k.header,"public":B64.encode(k.join_key().verifying_key().as_bytes())})
    }
    pub fn create(&self, k: &KeyManager) -> Result<()> {
        self.post("/vaults", Self::envelope(k))?;
        self.join(k)
    }
    pub fn update_header(&self, k: &KeyManager) -> Result<()> {
        self.upload_envelope(&k.header.id, Self::envelope(k))
    }
    pub fn upload_envelope(&self, id: &str, envelope: V) -> Result<()> {
        ensure!(valid_id(id), "库标识无效");
        response(
            self.send(Method::PUT, &format!("/vaults/{id}/keys"))
                .json(&envelope)
                .send()?,
        )?;
        Ok(())
    }
    pub fn join(&self, k: &KeyManager) -> Result<()> {
        let v = &k.header.id;
        ensure!(valid_id(v), "库标识无效");
        let r = self.get(&format!("/vaults/{v}/keys"))?;
        let h: Header = serde_json::from_value(r["header"].clone())?;
        ensure!(
            h.mode == k.header.mode && h.id == *v && h.version == k.header.version,
            "库模式或密钥版本不匹配"
        );
        self.prove_join(k, r["nonce"].as_str().context("挑战无效")?)
    }
    fn prove_join(&self, k: &KeyManager, nonce: &str) -> Result<()> {
        let v = &k.header.id;
        ensure!(valid_id(v) && !nonce.is_empty(), "挑战无效");
        let signature = k
            .join_key()
            .sign(challenge(v, self.device(), nonce).as_bytes());
        self.post(
            &format!("/vaults/{v}/join"),
            json!({"signature":B64.encode(signature.to_bytes())}),
        )?;
        Ok(())
    }
}
pub struct CloudVault {
    pub client: CloudClient,
    pub id: String,
}
impl CloudVault {
    pub fn connect(url: &str, id: &str) -> Result<Self> {
        ensure!(valid_id(id), "未关联同步库");
        Ok(Self {
            client: CloudClient::resume(url)?,
            id: id.into(),
        })
    }
    pub fn desktop(&self) -> Result<V> {
        self.client.get(&self.route("desktop"))
    }
    pub fn save_record(&self, data: &[u8]) -> Result<String> {
        let h = digest(data);
        self.put(&format!("objects/{h}"), data)?;
        Ok(h)
    }
    pub fn save_desktop(&self, mut meta: V, bytes: &[u8]) -> Result<V> {
        let h = self.save_record(bytes)?;
        meta["profile"] = json!(h);
        Ok(response(
            self.client
                .send(Method::PUT, &self.route("desktop"))
                .json(&meta)
                .send()?,
        )?
        .json()?)
    }
    pub fn promote(&self, op: &SyncOperation, data: &[u8]) -> Result<()> {
        if let Err(e) = crate::Remote::commit(self, op, data)
            && !is_conflict_error(&e)
        {
            return Err(e);
        }
        self.client.post(
            &self.route("captured"),
            json!({"id":op.op,"object":op.object}),
        )?;
        Ok(())
    }
    pub fn quarantine(&self, id: &str) -> Result<()> {
        self.client
            .post(&self.route("quarantine"), json!({"id":id}))?;
        Ok(())
    }
    fn route(&self, s: &str) -> String {
        format!("/vaults/{}/{s}", self.id)
    }
    fn put(&self, s: &str, data: &[u8]) -> Result<()> {
        ensure!(data.len() as u64 <= MAX_BLOB_BYTES, "单个密文超过 32 MiB");
        response(
            self.client
                .send(Method::PUT, &self.route(s))
                .body(data.to_vec())
                .send()?,
        )?;
        Ok(())
    }
    fn bytes(&self, s: &str) -> Result<Vec<u8>> {
        let response = response(self.client.send(Method::GET, &self.route(s)).send()?)?;
        let mut bytes = Vec::new();
        response.take(MAX_BLOB_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_BLOB_BYTES, "单个密文超过 32 MiB");
        Ok(bytes)
    }
}
impl crate::Remote for CloudVault {
    fn changes(&self, after: i64, snapshot: bool) -> Result<Vec<SyncOperation>> {
        let kind = if snapshot { "snapshot" } else { "changes" };
        Ok(serde_json::from_value(
            self.client
                .get(&self.route(&format!("{kind}?after={after}")))?,
        )?)
    }
    fn fetch(&self, hash: &str) -> Result<Vec<u8>> {
        ensure!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "摘要不合法"
        );
        self.bytes(&format!("objects/{hash}"))
    }
    fn fetch_batch(&self, digests: &[&str]) -> Result<Vec<Vec<u8>>> {
        fetch_parallel(digests, |hash| self.fetch(hash))
    }
    fn commit(&self, op: &SyncOperation, data: &[u8]) -> Result<()> {
        self.put(&format!("objects/{}", op.digest), data)?;
        self.client.post(&self.route("commit"), json!(op))?;
        Ok(())
    }
}
impl BackupProvider for CloudVault {
    fn test_connection(&self) -> Result<String> {
        self.list()?;
        Ok("云备份已连接".into())
    }
    fn list(&self) -> Result<Vec<RemoteBackupItem>> {
        Ok(serde_json::from_value(
            self.client.get(&self.route("backups"))?,
        )?)
    }
    fn upload(&self, n: &str, d: &[u8]) -> Result<()> {
        self.put(&format!("backups/{n}"), d).map_err(|e| {
            if is_conflict_error(&e) {
                anyhow::anyhow!("同名云备份已存在，请重新创建快照")
            } else {
                e
            }
        })
    }
    fn download(&self, n: &str) -> Result<Vec<u8>> {
        self.bytes(&format!("backups/{n}"))
    }
    fn delete(&self, n: &str) -> Result<()> {
        response(
            self.client
                .send(Method::DELETE, &self.route(&format!("backups/{n}")))
                .send()?,
        )?;
        Ok(())
    }
}

pub(crate) const FETCH_WIDTH: usize = 4;

// Use the caller for one request, at most three short-lived helpers for the rest.
// Joining in request order preserves the sequence even when later blobs arrive first.
fn fetch_parallel(
    hashes: &[&str],
    fetch: impl Fn(&str) -> Result<Vec<u8>> + Sync,
) -> Result<Vec<Vec<u8>>> {
    ensure!(hashes.len() <= FETCH_WIDTH, "同步批次过大");
    let Some((first, rest)) = hashes.split_first() else {
        return Ok(Vec::new());
    };
    std::thread::scope(|scope| {
        let fetch = &fetch;
        let jobs = rest
            .iter()
            .map(|hash| std::thread::Builder::new().spawn_scoped(scope, move || fetch(hash)))
            .collect::<std::io::Result<Vec<_>>>()?;
        let mut batch = vec![fetch(first)?];
        for job in jobs {
            batch.push(
                job.join()
                    .map_err(|_| anyhow::anyhow!("同步下载任务中断"))??,
            );
        }
        Ok(batch)
    })
}

#[cfg(test)]
mod fetch_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    #[test]
    fn parallel_fetch_is_bounded_and_keeps_request_order() -> Result<()> {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let delayed = |key: &str| -> Result<Vec<u8>> {
            let n = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(if key == "first" { 50 } else { 40 }));
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(key.as_bytes().to_vec())
        };
        let keys = ["first", "second", "third", "fourth"];
        let start = Instant::now();
        let serial = keys
            .iter()
            .map(|key| delayed(key))
            .collect::<Result<Vec<_>>>()?;
        let baseline = start.elapsed();
        let start = Instant::now();
        let batch = fetch_parallel(&keys, delayed)?;
        eprintln!(
            "simulated serial {baseline:?}, parallel {:?}, peak {}",
            start.elapsed(),
            peak.load(Ordering::SeqCst)
        );
        assert_eq!(batch, serial);
        assert!((2..=FETCH_WIDTH).contains(&peak.load(Ordering::SeqCst)));
        assert!(fetch_parallel(&["x"; FETCH_WIDTH + 1], delayed).is_err());
        assert!(fetch_parallel(&["a", "b"], |_| anyhow::bail!("failed")).is_err());
        Ok(())
    }
}
