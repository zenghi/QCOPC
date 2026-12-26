//! Signed, single-file QCOPC updater. The network modes can only check or stage.
//! Explicit offline apply is the only path to installation. Nothing is launched.
use anyhow::{anyhow, ensure, Context, Result};
use reqwest::{Client, StatusCode};
use ring::{
    digest::{Context as Digest, SHA256},
    signature::{UnparsedPublicKey, ED25519},
};
use serde::Deserialize;
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::{Host, Url};
use uuid::Uuid;

const BIN: &str = if cfg!(windows) { "qcopc.exe" } else { "qcopc" };
const RECORD: &str = ".qcopc-update.json";
const STAGED: &str = ".qcopc-update.bin";
const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MAX_MANIFEST: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: String,
    version: String,
    platform: String,
    file: String,
    bytes: u64,
    sha256: String,
    expires_at: u64,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn version(raw: &str) -> Result<[u32; 3]> {
    let bad = || anyhow!("版本应为三段非负整数，如 1.2.3");
    let mut segments = raw.split('.');
    let mut value = [0; 3];
    for n in &mut value {
        let s = segments.next().ok_or_else(bad)?;
        *n = s.parse().map_err(|_| bad())?;
        if n.to_string() != s {
            return Err(bad());
        }
    }
    if segments.next().is_some() {
        return Err(bad());
    }
    Ok(value)
}

fn hex<const N: usize>(value: &str) -> Result<[u8; N]> {
    ensure!(
        value.len() == 2 * N && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "十六进制字段无效"
    );
    let mut result = [0; N];
    for (i, v) in result.iter_mut().enumerate() {
        *v = u8::from_str_radix(&value[2 * i..2 * i + 2], 16)?;
    }
    Ok(result)
}

fn manifest(raw: &[u8], public: &[u8; 32]) -> Result<Manifest> {
    ensure!(raw.len() <= MAX_MANIFEST, "清单过大");
    let envelope: Envelope =
        serde_json::from_slice(raw).map_err(|_| anyhow!("更新清单格式错误"))?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(
            envelope.payload.as_bytes(),
            &hex::<64>(&envelope.signature)?,
        )
        .map_err(|_| anyhow!("更新清单签名未通过"))?;
    let m: Manifest =
        serde_json::from_str(&envelope.payload).map_err(|_| anyhow!("签名清单字段错误"))?;
    ensure!(
        m.schema == "qcopc-update-v1" && m.file == BIN,
        "清单不适用于 QCOPC 主程序"
    );
    ensure!(
        m.platform == format!("{}-{}", env::consts::OS, env::consts::ARCH),
        "系统或架构不匹配"
    );
    ensure!((1..=MAX_BYTES).contains(&m.bytes), "更新包大小超出限制");
    hex::<32>(&m.sha256)?;
    version(&m.version)?;
    Ok(m)
}

fn required(key: &str) -> Result<String> {
    env::var(key).map_err(|_| anyhow!("请配置 {key}"))
}

fn source(raw: &str, loopback: bool) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow!("更新地址无效"))?;
    let local = matches!(url.host(),Some(Host::Ipv4(ip)) if ip.is_loopback())
        || matches!(url.host(),Some(Host::Ipv6(ip)) if ip.is_loopback());
    ensure!(
        (url.scheme() == "https" || (loopback && local && url.scheme() == "http"))
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().ends_with("/manifest.json"),
        "更新地址必须是 HTTPS 清单地址，且不含凭证、查询参数或片段"
    );
    Ok(url)
}

// An operator-owned private installation directory is required. Refuse symlink
// targets and special files, including any previous temporary state.
fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.file_type().is_file(), "更新目录包含非常规文件");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn exclusive(path: &Path) -> Result<File> {
    regular(path)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .context("服务或另一个更新进程正在占用目录")?;
    Ok(file)
}

// Create and flush replacements on the destination volume. A verified copy is
// renamed directly over the old file, never by first deleting the destination.
fn replace(dir: &Path, dest: &str, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let target = dir.join(dest);
    regular(&target)?;
    let temp = dir.join(format!(".qcopc-{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, target)?;
        #[cfg(unix)]
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn valid_bytes(data: &[u8], m: &Manifest) -> Result<()> {
    ensure!(
        data.len() as u64 == m.bytes
            && ring::digest::digest(&SHA256, data).as_ref() == hex::<32>(&m.sha256)?,
        "更新包长度或 SHA-256 校验失败"
    );
    Ok(())
}

fn matches_installed(file: &Path, m: &Manifest) -> Result<bool> {
    let mut f = File::open(file)?;
    if f.metadata()?.len() != m.bytes {
        return Ok(false);
    }
    let mut digest = Digest::new(&SHA256);
    let mut bytes = [0; 65536];
    loop {
        let n = f.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        digest.update(&bytes[..n]);
    }
    Ok(digest.finish().as_ref() == hex::<32>(&m.sha256)?)
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    ensure!(
        regular(path)? && fs::metadata(path)?.len() <= max,
        "本地文件缺失或过大"
    );
    let mut data = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= max, "本地文件过大");
    Ok(data)
}

async fn download(client: &Client, url: Url, max: u64) -> Result<Vec<u8>> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|_| anyhow!("获取更新失败"))?;
    ensure!(
        resp.status() == StatusCode::OK && resp.content_length().is_none_or(|n| n <= max),
        "更新服务未返回有效文件"
    );
    let mut data = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| anyhow!("下载中断"))? {
        ensure!(
            chunk.len() as u64 <= max - data.len() as u64,
            "下载文件过大"
        );
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

struct Install {
    dir: PathBuf,
    public: [u8; 32],
    floor: [u32; 3],
}
impl Install {
    fn load() -> Result<Self> {
        let dir = PathBuf::from(required("QCO_UPDATE_DIR")?);
        ensure!(
            dir.is_absolute() && fs::symlink_metadata(&dir)?.is_dir() && regular(&dir.join(BIN))?,
            "请指定已有 QCOPC 的绝对安装目录"
        );
        let mut floor = version(env!("CARGO_PKG_VERSION"))?;
        if let Some(current) = env::var_os("QCO_UPDATE_CURRENT_VERSION") {
            floor = floor.max(version(current.to_str().context("当前版本无效")?)?);
        }
        Ok(Self {
            dir,
            public: hex(&required("QCO_UPDATE_PUBLIC_KEY")?)?,
            floor,
        })
    }

    fn last(&self) -> Result<Option<Manifest>> {
        let record = self.dir.join(RECORD);
        if !regular(&record)? {
            return Ok(None);
        }
        // A previously accepted signed manifest remains a rollback floor after expiry.
        Ok(Some(manifest(
            &read_limited(&record, MAX_MANIFEST as u64)?,
            &self.public,
        )?))
    }

    async fn refresh(&self, client: &Client, url: &Url, stage: bool) -> Result<()> {
        let _lock = exclusive(&self.dir.join(".qcopc-update.lock"))?;
        let raw = download(client, url.clone(), MAX_MANIFEST as u64).await?;
        let m = manifest(&raw, &self.public)?;
        ensure!(m.expires_at > now()?, "清单已过期");
        let requested = version(&m.version)?;
        ensure!(requested >= self.floor, "拒绝低于当前版本的更新");
        if let Some(old) = self.last()? {
            let previous = version(&old.version)?;
            ensure!(requested >= previous, "拒绝回退到较早版本");
            if requested == previous {
                ensure!(
                    old.sha256 == m.sha256 && old.bytes == m.bytes,
                    "同一版本的发布内容发生变化"
                );
            }
        }
        if requested == self.floor || matches_installed(&self.dir.join(BIN), &m)? {
            println!("无需更新");
            return Ok(());
        }
        if !stage {
            println!("发现可用版本 {}", m.version);
            return Ok(());
        }
        // A signed version has already been canonicalized as three integers.
        // The host is pinned to the manifest's origin. No payload-supplied URL.
        let next = url.join(&format!("{}/{BIN}", m.version))?;
        let staged = self.dir.join(STAGED);
        if !regular(&staged)? || !matches_installed(&staged, &m)? {
            let bytes = download(client, next, m.bytes).await?;
            valid_bytes(&bytes, &m)?;
            replace(&self.dir, STAGED, |file| {
                file.write_all(&bytes)?;
                Ok(())
            })?;
        }
        ensure!(m.expires_at > now()?, "清单在下载期间已过期");
        replace(&self.dir, RECORD, |file| {
            file.write_all(&raw)?;
            Ok(())
        })?;
        println!("已验证并暂存 {}，主程序未改动", m.version);
        Ok(())
    }

    fn apply(&self) -> Result<()> {
        ensure!(
            env::var("QCO_UPDATE_APPLY").as_deref() == Ok("1"),
            "替换前必须显式设置 QCO_UPDATE_APPLY=1"
        );
        let _lock = exclusive(&self.dir.join(".qcopc-update.lock"))?;
        let data = PathBuf::from(required("QCO_DATA_DIR")?);
        ensure!(
            data.is_absolute() && data.is_dir() && regular(&data.join("qcopc.lock"))?,
            "请指定已初始化的主服务绝对数据目录"
        );
        let _server = exclusive(&data.join("qcopc.lock"))?;
        let m = self.last()?.context("没有已验证的暂存清单")?;
        ensure!(
            m.expires_at > now()? && version(&m.version)? > self.floor,
            "清单过期或版本不高于当前版本"
        );
        let live = self.dir.join(BIN);
        ensure!(regular(&live)?, "主程序不存在");
        if matches_installed(&live, &m)? {
            println!("此版本已安装");
            return Ok(());
        }
        let bytes = read_limited(&self.dir.join(STAGED), m.bytes)?;
        valid_bytes(&bytes, &m)?;
        let permissions = fs::metadata(&live)?.permissions();
        replace(&self.dir, &format!("{BIN}.previous"), |file| {
            std::io::copy(&mut File::open(&live)?, file)?;
            Ok(())
        })?;
        replace(&self.dir, BIN, |file| {
            file.write_all(&bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(permissions.mode() & 0o777))?;
            }
            #[cfg(not(unix))]
            file.set_permissions(permissions)?;
            Ok(())
        })?;
        println!(
            "已替换为 {}，上版保存在 {BIN}.previous，未启动任何程序",
            m.version
        );
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mode = env::args().nth(1).unwrap_or_default();
    ensure!(
        matches!(mode.as_str(), "check" | "stage" | "watch" | "apply"),
        "用法 qcopc-updater check | stage | watch | apply"
    );
    let install = Install::load()?;
    if mode == "apply" {
        return install.apply();
    }
    let url = source(
        &required("QCO_UPDATE_MANIFEST_URL")?,
        env::var("QCO_UPDATE_TEST_LOOPBACK").as_deref() == Ok("1"),
    )?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(120))
        .build()?;
    if mode != "watch" {
        return install.refresh(&client, &url, mode == "stage").await;
    }
    let seconds: u64 = env::var("QCO_UPDATE_INTERVAL_SECS")
        .unwrap_or_else(|_| "21600".into())
        .parse()?;
    ensure!(
        (300..=86400).contains(&seconds),
        "检查周期应为 300 到 86400 秒"
    );
    loop {
        if let Err(err) = install.refresh(&client, &url, true).await {
            eprintln!("更新检查失败：{err}")
        }
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_order_and_scheme() {
        assert!(version("0.11.0").unwrap() > version("0.2.0").unwrap());
        for v in [
            "v1.0.0",
            "01.0.0",
            "2.3",
            "1.0.-1",
            "1.2.3/path",
            "0.2.0-rc.1",
        ] {
            assert!(version(v).is_err())
        }
        assert!(source("http://127.0.0.1/manifest.json", false).is_err());
        assert!(source("http://example.org/manifest.json", true).is_err());
        assert!(source("https://foo:pass@example.org/manifest.json", false).is_err());
        assert!(source("https://example.org/manifest.json", false).is_ok());
        assert!(source("https://example.org/manifest.json?sig=hidden", false).is_err());
    }
}
