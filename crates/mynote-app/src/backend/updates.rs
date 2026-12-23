//! Desktop updates are independent of account state, vault paths and sync credentials.
use super::sync::SERVICE;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::blocking::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
fn public_key() -> &'static str {
    option_env!("MYNOTE_UPDATE_PUBLIC_KEY")
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .unwrap_or_else(|| include_str!("../../update-public-key.txt").trim())
}
const MAX_SIZE: u64 = 256 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_secs(6 * 3600);
const PLATFORM: &str = if cfg!(all(windows, target_arch = "x86_64")) {
    "windows-x64"
} else if cfg!(all(windows, target_arch = "aarch64")) {
    "windows-arm64"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "macos-arm64"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    "macos-x86_64"
} else {
    "unsupported"
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub check: bool,
    pub download: bool,
    pub on_exit: bool,
    pub checked: Option<i64>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            check: true,
            download: true,
            on_exit: cfg!(windows),
            checked: None,
        }
    }
}

fn prefs_path() -> PathBuf {
    mynote_core::config_file_path().with_file_name("desktop-updates.json")
}
fn attempt_path() -> PathBuf {
    prefs_path().with_file_name("desktop-update-attempt")
}

// Cleanup runs only on an actual startup, never when constructing a temporary test backend.
pub fn startup() -> Result<()> {
    let current = Version::parse(CURRENT)?;
    cleanup(&cache()?, &current)?;
    if fs::read_to_string(attempt_path())
        .ok()
        .is_some_and(|s| valid_version(&s).is_ok_and(|version| version <= current))
    {
        fs::remove_file(attempt_path())?;
    }
    Ok(())
}

fn cache() -> Result<PathBuf> {
    let path = dirs::cache_dir()
        .context("无法获取缓存目录")?
        .join("mynote")
        .join("updates");
    fs::create_dir_all(&path)?;
    ensure!(fs::symlink_metadata(&path)?.is_dir(), "更新缓存目录无效");
    Ok(path)
}

fn valid_version(s: &str) -> Result<Version> {
    let v = Version::parse(s)?;
    ensure!(
        v.pre.is_empty() && v.build.is_empty() && v.major < 99 && v.minor < 100 && v.patch < 100,
        "非正式版本"
    );
    Ok(v)
}
pub fn portable() -> bool {
    static PORTABLE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::current_exe().is_ok_and(|exe| {
            if cfg!(target_os = "macos") {
                exe.parent()
                    .and_then(Path::parent)
                    .is_some_and(|contents| contents.join("Resources/MyNote.portable").is_file())
            } else {
                exe.with_file_name("MyNote.portable").is_file()
            }
        })
    });
    *PORTABLE
}

fn artifact_key() -> String {
    if portable() {
        format!("{PLATFORM}-portable")
    } else {
        PLATFORM.to_owned()
    }
}

fn filename(v: &str) -> String {
    if portable() {
        format!("MyNote-{v}-{PLATFORM}-portable.zip")
    } else if cfg!(windows) {
        format!("MyNote-{v}-{PLATFORM}-Setup.exe")
    } else {
        format!("MyNote-{v}-{PLATFORM}.pkg")
    }
}

// Remove only completed installers from this updater, never a vault or an arbitrary download.
fn cleanup(dir: &Path, installed: &Version) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(v) = name
            .strip_prefix("MyNote-")
            .and_then(|s| s.split_once('-'))
            .map(|p| p.0)
        else {
            continue;
        };
        if name == filename(v) && valid_version(v).is_ok_and(|version| version <= *installed) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(Deserialize)]
struct Release {
    version: String,
    notes: String,
    files: std::collections::HashMap<String, Artifact>,
}
#[derive(Clone, Deserialize)]
struct Artifact {
    size: u64,
    sha256: String,
}

#[derive(Clone)]
pub struct Update {
    pub version: String,
    pub notes: String,
    file: Artifact,
}
impl Update {
    fn attempted(&self) -> bool {
        cfg!(windows)
            && !portable()
            && fs::read_to_string(attempt_path()).is_ok_and(|v| v == self.version)
    }
    pub fn mb(&self) -> f64 {
        self.file.size as f64 / 1048576.
    }
    fn verify(bytes: &[u8], key: &str, current: &str) -> Result<Option<Self>> {
        let signed: Envelope = serde_json::from_slice(bytes)?;
        let public = VerifyingKey::from_bytes(
            &STANDARD
                .decode(key)?
                .try_into()
                .map_err(|_| anyhow::anyhow!("更新公钥无效"))?,
        )?;
        public.verify_strict(
            signed.payload.as_bytes(),
            &Signature::from_slice(&STANDARD.decode(signed.signature)?)?,
        )?;
        let mut release: Release = serde_json::from_str(&signed.payload)?;
        let v = valid_version(&release.version)?;
        if v <= Version::parse(current)? {
            return Ok(None);
        }
        let mut file = release
            .files
            .remove(&artifact_key())
            .context("没有适合此系统的安装包")?;
        ensure!(
            (1..=MAX_SIZE).contains(&file.size)
                && file.sha256.len() == 64
                && file.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "安装包信息无效"
        );
        file.sha256.make_ascii_lowercase();
        ensure!(release.notes.chars().count() <= 2000, "更新说明过长");
        Ok(Some(Self {
            version: release.version,
            notes: release.notes,
            file,
        }))
    }
    fn path(&self) -> Result<PathBuf> {
        Ok(cache()?.join(filename(&self.version)))
    }
    fn validate(
        &self,
        mut input: impl Read,
        mut out: impl Write,
        mut progress: impl FnMut(u8),
    ) -> Result<()> {
        let mut hash = Sha256::new();
        let mut total = 0u64;
        let mut percent = 0;
        let mut buf = [0u8; 65536];
        loop {
            let count = input.read(&mut buf)?;
            if count == 0 {
                break;
            }
            total += count as u64;
            ensure!(total <= self.file.size, "安装包超出预期大小");
            hash.update(&buf[..count]);
            out.write_all(&buf[..count])?;
            let next = (total * 100 / self.file.size) as u8;
            if next != percent {
                percent = next;
                progress(percent)
            }
        }
        ensure!(
            total == self.file.size && hex::encode(hash.finalize()) == self.file.sha256,
            "安装包校验失败"
        );
        Ok(())
    }
    fn validate_local(&self, path: &Path) -> Result<()> {
        ensure!(fs::symlink_metadata(path)?.is_file(), "缓存文件无效");
        self.validate(fs::File::open(path)?, std::io::sink(), |_| {})
    }
    fn download(&self, progress: impl FnMut(u8)) -> Result<()> {
        let path = self.path()?;
        if self.validate_local(&path).is_ok() {
            return Ok(());
        }
        let url = format!(
            "{SERVICE}/v1/updates/{}/{}",
            self.version,
            filename(&self.version)
        );
        let response = client(300)?.get(url).send()?;
        ensure!(response.status().as_u16() == 200, "下载服务暂不可用");
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        self.validate(response, &mut tmp, progress)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn reveal_portable(&self) -> Result<()> {
        ensure!(portable(), "不是便携版");
        let path = self.path()?;
        self.validate_local(&path)?;
        if cfg!(windows) {
            Command::new("explorer.exe")
                .arg(path.parent().context("无法打开下载目录")?)
                .spawn()?;
        } else {
            Command::new("/usr/bin/open").arg("-R").arg(path).spawn()?;
        }
        Ok(())
    }
    fn launch(&self, restart: bool) -> Result<()> {
        ensure!(!portable(), "便携版请手动解压更新");
        let path = self.path()?;
        #[cfg(windows)]
        let _lock = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)?
        };
        self.validate_local(&path)?;
        ensure!(
            valid_version(&self.version)? > Version::parse(CURRENT)?,
            "不能降级"
        );
        if cfg!(windows) {
            let exe = std::env::current_exe()?;
            let dir = exe.parent().context("无法定位安装目录")?;
            ensure!(
                dir.join("unins000.dat").is_file() && dir.join("unins000.exe").is_file(),
                "请从已安装的 MyNote 启动更新"
            );
            let mut cmd = Command::new(&path);
            cmd.args([
                "/SP-",
                "/VERYSILENT",
                "/NORESTART",
                "/SUPPRESSMSGBOXES",
                "/NOCLOSEAPPLICATIONS",
                "/NORESTARTAPPLICATIONS",
                "/MYNOTEUPDATE=1",
            ]);
            if restart {
                cmd.arg("/MYNOTERESTART=1");
            }
            // An interrupted install must not trigger an unattended retry on every exit.
            mynote_core::secure_vault::atomic(&attempt_path(), self.version.as_bytes())?;
            cmd.spawn()?;
        } else if cfg!(target_os = "macos") {
            Command::new("/usr/bin/open").arg(&path).spawn()?;
        } else {
            bail!("暂不支持此平台")
        }
        Ok(())
    }
}

fn client(seconds: u64) -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(seconds))
        .build()?)
}
fn check() -> Result<Option<Update>> {
    let key = public_key();
    let response = client(20)?
        .get(format!("{SERVICE}/v1/updates/latest.json"))
        .send()
        .context("连接更新服务失败，请检查网络")?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 | 503 => bail!("更新服务暂未开放，请稍后重试"),
        404 => bail!("暂未发布更新清单"),
        code => bail!("更新检查失败（HTTP {code}），请稍后再试"),
    }
    let mut bytes = Vec::new();
    response.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "更新清单过大");
    Update::verify(&bytes, key, CURRENT).context("无法验证此版本的更新清单")
}

enum Event {
    Checked(Result<Option<Update>>),
    Progress(u8),
    Downloaded(Result<()>),
}

pub struct Updater {
    pub prefs: Preferences,
    pub available: Option<Update>,
    pub ready: bool,
    pub progress: Option<u8>,
    pub status: String,
    pub restart: bool,
    next: Instant,
    job: Option<Receiver<Event>>,
}

impl Updater {
    pub fn new() -> Self {
        let prefs = fs::read(prefs_path())
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        let configured = !public_key().is_empty();
        Self {
            prefs,
            available: None,
            ready: false,
            progress: None,
            restart: false,
            status: if configured {
                "尚未检查更新"
            } else {
                "此构建未配置更新公钥"
            }
            .into(),
            next: Instant::now() + Duration::from_secs(10),
            job: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn save(&mut self, prefs: Preferences) -> Result<()> {
        let path = prefs_path();
        fs::create_dir_all(path.parent().unwrap())?;
        mynote_core::secure_vault::atomic(&path, &serde_json::to_vec(&prefs)?)?;
        self.prefs = prefs;
        Ok(())
    }
    pub fn check(&mut self) {
        if self.busy() {
            return;
        }
        self.next = Instant::now() + INTERVAL;
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.status = "正在检查更新…".into();
        std::thread::spawn(move || {
            let _ = tx.send(Event::Checked(check()));
        });
    }
    pub fn download(&mut self) {
        if self.busy() || self.ready {
            return;
        }
        let Some(update) = self.available.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.job = Some(rx);
        self.progress = Some(0);
        self.status = "正在下载更新…".into();
        std::thread::spawn(move || {
            let result = update.download(|percent| {
                let _ = tx.send(Event::Progress(percent));
            });
            let _ = tx.send(Event::Downloaded(result));
        });
    }
    pub fn poll(&mut self) -> bool {
        if self.job.is_none() && self.prefs.check && Instant::now() >= self.next {
            self.check();
            return true;
        }
        let mut changed = false;
        while let Some(rx) = &self.job {
            let event = match rx.try_recv() {
                Ok(Event::Progress(value)) => {
                    self.progress = Some(value);
                    changed = true;
                    continue;
                }
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.ready = false;
                    self.available = None;
                    self.status = "更新任务中断，请重试".into();
                    self.job = None;
                    self.progress = None;
                    return true;
                }
            };
            self.job = None;
            self.progress = None;
            match event {
                Event::Checked(Ok(update)) => {
                    let prefs = Preferences {
                        checked: Some(jiff::Timestamp::now().as_second()),
                        ..self.prefs
                    };
                    let _ = self.save(prefs);
                    self.prefs = prefs;
                    self.ready =
                        self.ready
                            && self.available.as_ref().zip(update.as_ref()).is_some_and(
                                |(a, b)| a.version == b.version && a.file.sha256 == b.file.sha256,
                            );
                    self.available = update;
                    self.status =
                        if self.ready && self.available.as_ref().is_some_and(Update::attempted) {
                            "上次安装未完成，请手动重试"
                        } else if self.ready {
                            "已下载并通过校验"
                        } else if self.available.is_some() {
                            "发现新版本"
                        } else {
                            "当前已是最新版本"
                        }
                        .into();
                    if self.prefs.download {
                        self.download()
                    }
                }
                Event::Checked(Err(e)) => {
                    // A stale download must not be launched after a failed re-check.
                    self.available = None;
                    self.ready = false;
                    self.status = e.to_string();
                }
                Event::Downloaded(result) => {
                    self.ready = result.is_ok();
                    self.status =
                        if self.ready && self.available.as_ref().is_some_and(Update::attempted) {
                            "上次安装未完成，请手动重试"
                        } else if self.ready {
                            "已下载并通过校验"
                        } else {
                            "下载或校验失败，请重新下载"
                        }
                        .into();
                }
                Event::Progress(_) => unreachable!(),
            }
            return true;
        }
        changed
    }
    pub fn launch_on_exit(&mut self, safe: bool) -> Result<()> {
        let restart = std::mem::take(&mut self.restart);
        if portable() || !(restart || self.prefs.on_exit && cfg!(windows)) {
            return Ok(());
        }
        if !safe || !self.ready || self.busy() {
            ensure!(!restart, "更新已暂缓，请等待保存、同步和备份完成");
            return Ok(());
        }
        let Some(update) = &self.available else {
            ensure!(!restart, "请重新检查更新");
            return Ok(());
        };
        if !restart && update.attempted() {
            return Ok(());
        }
        if let Err(e) = update.launch(restart) {
            self.ready = false;
            self.status = "无法启动安装，请重新下载或检查安装目录".into();
            if restart {
                return Err(e);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn signed(version: &str, content: &[u8]) -> (Vec<u8>, String) {
        let key = SigningKey::from_bytes(&[17; 32]);
        let payload = serde_json::json!({"version":version,"notes":"新版","files":{
            (artifact_key()):{"sha256":hex::encode(Sha256::digest(content)),"size":content.len()}
        }})
        .to_string();
        let signature = STANDARD.encode(key.sign(payload.as_bytes()).to_bytes());
        (
            serde_json::to_vec(&serde_json::json!({"payload":payload,"signature":signature}))
                .unwrap(),
            STANDARD.encode(key.verifying_key().to_bytes()),
        )
    }

    // Interop fixture generated by scripts/publish-updates.mjs with a disposable test key.
    #[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
    #[test]
    fn accepts_node_signed_manifest_and_matching_artifact() {
        let bytes = include_bytes!("../../tests/fixtures/update.json");
        let fixture: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let update = Update::verify(bytes, fixture["key"].as_str().unwrap(), "0.3.9")
            .unwrap()
            .unwrap();
        assert_eq!(update.notes, "测试发布");
        let mut progress = 0;
        update
            .validate(&b"test installer"[..], std::io::sink(), |p| progress = p)
            .unwrap();
        assert_eq!(progress, 100);
    }

    #[test]
    fn embedded_key_is_valid_and_rejects_other_signers() {
        let key = public_key();
        let bytes: [u8; 32] = STANDARD.decode(key).unwrap().try_into().unwrap();
        VerifyingKey::from_bytes(&bytes).unwrap();
        assert!(Update::verify(&signed("0.3.11", b"file").0, key, CURRENT).is_err());
    }

    #[test]
    fn failed_recheck_drops_stale_update() {
        let mut u = Updater::new();
        let (bytes, key) = signed("0.3.11", b"artifact");
        u.available = Update::verify(&bytes, &key, "0.3.10").unwrap();
        u.ready = true;
        let (tx, rx) = mpsc::channel();
        u.job = Some(rx);
        tx.send(Event::Checked(Err(anyhow::anyhow!("签名验证失败"))))
            .unwrap();
        assert!(u.poll());
        assert!(!u.ready && !u.busy() && u.available.is_none());
        assert_eq!(u.status, "签名验证失败");
    }

    #[test]
    fn unsafe_exit_defers_installation_and_clears_restart_request() {
        let mut u = Updater::new();
        u.ready = true;
        u.restart = true;
        assert!(u.launch_on_exit(false).is_err());
        assert!(!u.restart);
        assert!(u.launch_on_exit(false).is_ok());
    }

    #[test]
    fn requires_a_newer_signed_stable_release() {
        let (data, key) = signed("0.3.10", b"file");
        assert!(Update::verify(&data, &key, "0.3.9").unwrap().is_some());
        for v in ["0.3.10", "0.4.0"] {
            assert!(Update::verify(&data, &key, v).unwrap().is_none());
        }
        let tampered = String::from_utf8(data).unwrap().replace("0.3.10", "0.3.11");
        assert!(Update::verify(tampered.as_bytes(), &key, "0.3.9").is_err());
        for v in ["0.3.11-beta.1", "../file", "1.02.3", "99.0.0"] {
            let (invalid, key) = signed(v, b"file");
            assert!(Update::verify(&invalid, &key, "0.3.9").is_err());
        }
    }
    #[test]
    fn verifies_download_and_rechecks_file_before_install() {
        let (data, key) = signed("0.3.10", b"good");
        let update = Update::verify(&data, &key, "0.3.9").unwrap().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("asset");
        fs::write(&path, b"good").unwrap();
        update.validate_local(&path).unwrap();
        for bytes in ["bad", "fake", "oversize"] {
            fs::write(&path, bytes).unwrap();
            assert!(update.validate_local(&path).is_err());
        }
    }
    #[test]
    fn startup_cleanup_spares_newer_downloads_and_user_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let files = [
            filename("0.3.8"),
            filename("0.3.9"),
            filename("0.3.10"),
            "keep.md".into(),
            "MyNote-0.3.7.mnbak".into(),
            "other.exe".into(),
        ];
        for f in &files {
            fs::write(dir.join(f), b"fixture").unwrap()
        }
        cleanup(dir, &Version::parse("0.3.9").unwrap()).unwrap();
        for (i, f) in files.iter().enumerate() {
            assert_eq!(dir.join(f).exists(), i >= 2)
        }
    }
    #[test]
    fn preferences_keep_explicit_opt_out() {
        let cfg: Preferences =
            serde_json::from_str(r#"{"check":false,"download":false,"on_exit":false}"#).unwrap();
        assert!(!cfg.check && !cfg.download && !cfg.on_exit);
        let defaults: Preferences = serde_json::from_str("{}").unwrap();
        assert!(defaults.download && defaults.check);
    }
}
