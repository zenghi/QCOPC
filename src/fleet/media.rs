use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ring::digest::{digest, SHA256};
use std::{
    fs,
    io::{Cursor, Write},
};

pub(super) fn encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}
fn hash(data: &[u8]) -> String {
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}
fn limit(cap: &str) -> usize {
    if cap == "video" {
        8 * 1024 * 1024
    } else {
        2 * 1024 * 1024
    }
}
fn mime(cap: &str) -> &'static str {
    if cap == "video" {
        "video/mp4"
    } else {
        "image/png"
    }
}
fn png_ok(bytes: &[u8]) -> bool {
    let Ok(mut r) = png::Decoder::new(Cursor::new(bytes)).read_info() else {
        return false;
    };
    let (w, h) = r.info().size();
    if !(64..=4096).contains(&w)
        || !(64..=4096).contains(&h)
        || w * h > 9_000_000
        || r.info().animation_control.is_some()
    {
        return false;
    }
    let Some(n) = r.output_buffer_size().filter(|n| *n <= 40_000_000) else {
        return false;
    };
    r.next_frame(&mut vec![0; n]).is_ok() && r.finish().is_ok()
}
// Production nodes emit non-fragmented H.264 MP4. Reject truncated boxes,
// unknown top-level constructs and files with no video track or media.
fn mp4_ok(mut data: &[u8]) -> bool {
    if data.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let mut video = false;
    let mut payload = false;
    while !data.is_empty() {
        if data.len() < 8 {
            return false;
        }
        let len = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        if len < 8 || len > data.len() {
            return false;
        }
        let body = &data[8..len];
        match &data[4..8] {
            b"moov" => {
                video =
                    body.windows(4).any(|w| w == b"vide") && body.windows(4).any(|w| w == b"avc1")
            }
            b"mdat" => payload = body.len() > 1024,
            b"ftyp" | b"free" | b"wide" | b"skip" => {}
            _ => return false,
        }
        data = &data[len..];
    }
    payload && video
}
fn decode(cap: &str, b64: &str) -> Validation<Vec<u8>> {
    if b64.len() > limit(cap) * 4 / 3 + 4 {
        return Err("素材过大".into());
    }
    let data = STANDARD.decode(b64).map_err(|_| "素材编码错误")?;
    if data.len() > limit(cap)
        || !(if cap == "video" {
            mp4_ok(&data)
        } else {
            png_ok(&data)
        })
    {
        return Err("素材格式或分辨率不合要求".into());
    }
    Ok(data)
}
// Only newly created output files are disposable. An input may be shared
// by several campaigns and is never removed on a failed delivery.
pub(super) struct PendingOutput {
    path: PathBuf,
    key: String,
    size: usize,
    hash: String,
    committed: bool,
}

impl PendingOutput {
    pub(super) fn attach(&self, w: &mut Work) {
        w.asset = self.key.clone();
        w.size = self.size;
        w.hash = self.hash.clone();
    }

    pub(super) fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for PendingOutput {
    fn drop(&mut self) {
        if !self.committed && fs::remove_file(&self.path).is_err() {
            eprintln!("未能清理未提交的制作文件");
        }
    }
}

impl Fleet {
    fn save_input(&self, bytes: &[u8]) -> Validation<String> {
        let key = hash(bytes);
        fs::create_dir_all(&self.dir).map_err(|_| "无法打开素材目录")?;
        fs::write(self.dir.join(format!("in-{key}")), bytes).map_err(|_| "素材保存失败")?;
        Ok(key)
    }
    fn read(&self, prefix: &str, key: &str, cap: &str) -> Validation<Vec<u8>> {
        let valid = if prefix == "in-" {
            key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit())
        } else {
            key.len() == 36 && uuid::Uuid::parse_str(key).is_ok()
        };
        if !valid {
            return Err("素材标识无效".into());
        }
        let path = self.dir.join(format!("{prefix}{key}"));
        if fs::metadata(&path).map_err(|_| "找不到素材")?.len() > limit(cap) as u64 {
            return Err("素材超出限制".into());
        }
        fs::read(path).map_err(|_| "素材读取失败".into())
    }
    pub(super) fn read_input(&self, key: &str) -> Validation<Vec<u8>> {
        let data = self.read("in-", key, "poster")?;
        if hash(&data) != key {
            return Err("商品实拍校验失败".into());
        }
        Ok(data)
    }
    pub(super) fn read_asset(&self, key: &str, cap: &str) -> Validation<Vec<u8>> {
        self.read("out-", key, cap)
    }
    pub(super) fn save_output(
        &self,
        cap: &str,
        b64: &str,
    ) -> std::io::Result<Option<PendingOutput>> {
        // Reject invalid media as a tool failure. An I/O failure belongs
        // to the coordinator and the same valid bytes can be delivered again.
        let Ok(data) = decode(cap, b64) else {
            return Ok(None);
        };
        let key = format!("out-{}", id());
        let path = self.dir.join(&key);
        fs::create_dir_all(&self.dir)?;
        let mut file = fs::File::create_new(&path)?;
        let pending = PendingOutput {
            path,
            key,
            size: data.len(),
            hash: hash(&data),
            committed: false,
        };
        let saved = file.write_all(&data).and_then(|_| file.sync_data());
        drop(file);
        saved?;
        Ok(Some(pending))
    }
    pub(super) fn verified(&self, w: &Work) -> Validation<Vec<u8>> {
        let data = self.read_asset(w.asset.strip_prefix("out-").ok_or("没有素材")?, &w.cap)?;
        if hash(&data) != w.hash {
            return Err("素材校验失败，已停止发送".into());
        }
        Ok(data)
    }
}
impl Engine {
    pub fn publish_media(&self, gid: &str) -> Validation<Value> {
        let w = self
            .store
            .read(|l| l.fleet.final_asset(gid).cloned())
            .ok_or("尚未生成素材")?;
        let data = self.fleet.verified(&w)?;
        Ok(json!({"mime_type":mime(&w.cap),"data_base64":encode(&data)}))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Upload {
    data_base64: String,
}
pub(super) async fn upload(State(e): State<Engine>, Json(data): Json<Upload>) -> Response {
    response((|| {
        if !e.store.read(|l| e.fleet.enabled(&l.fleet)) {
            return Err("未配置制作节点".into());
        }
        let raw = decode("poster", &data.data_base64)?;
        Ok(json!({"id":e.fleet.save_input(&raw)?}))
    })())
}
pub(super) async fn download(State(e): State<Engine>, Path(id): Path<String>) -> Response {
    let w = e.store.read(|l| {
        l.fleet
            .tasks
            .iter()
            .find(|w| w.id == id && w.state == "done" && !w.asset.is_empty())
            .cloned()
    });
    if let Some(w) = w {
        if let Ok(data) = e.fleet.verified(&w) {
            return (
                [
                    (header::CONTENT_TYPE, mime(&w.cap)),
                    (header::CONTENT_DISPOSITION, "attachment"),
                ],
                data,
            )
                .into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}
