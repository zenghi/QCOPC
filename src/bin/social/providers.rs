use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use config::decimal;
use reqwest::{
    multipart::{Form, Part},
    Method, RequestBuilder,
};
use tokio::time::sleep;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Media {
    mime_type: String,
    data_base64: String,
}

pub struct Upload {
    photo: bool,
    part: Part,
}

impl Media {
    pub fn decode(&self, cfg: &Config) -> Option<Upload> {
        let (name, max, photo): (&str, usize, bool) = match self.mime_type.as_str() {
            "image/png" => ("image.png", 2 * 1024 * 1024, true),
            "video/mp4" => ("video.mp4", 8 * 1024 * 1024, false),
            _ => return None,
        };
        if self.data_base64.len() > max.div_ceil(3) * 4 {
            return None;
        }
        let bytes = STANDARD.decode(&self.data_base64).ok()?;
        if bytes.len() > max
            || if photo {
                !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            } else {
                bytes.len() < 12 || &bytes[4..8] != b"ftyp"
            }
        {
            return None;
        }
        if cfg.leaks(&String::from_utf8_lossy(&bytes)) {
            return None;
        }
        let part = Part::bytes(bytes)
            .file_name(name)
            .mime_str(&self.mime_type)
            .ok()?;
        Some(Upload { photo, part })
    }
}

impl Bridge {
    // Do not include a provider URL, token, or upstream error body in diagnostics.
    pub async fn fetch(&self, req: RequestBuilder, allowed: &[u16]) -> Option<(u16, Value)> {
        let mut res = req.send().await.ok()?;
        let status = res.status().as_u16();
        if !allowed.contains(&status) {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.ok()? {
            if body.len() + chunk.len() > 2 * 1024 * 1024 {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        let v: Value = serde_json::from_slice(&body).ok()?;
        if self.cfg.leaks(&v.to_string()) || !v["error"].is_null() {
            return None;
        }
        Some((status, v))
    }
    pub fn telegram(&self, action: &str) -> Option<RequestBuilder> {
        let tg = self.cfg.tg.as_ref()?;
        #[cfg(not(test))]
        let origin = "https://api.telegram.org";
        #[cfg(test)]
        let origin = &self.cfg.mock;
        Some(
            self.client
                .post(format!("{origin}/bot{}/{action}", tg.token)),
        )
    }
    pub async fn send_tg(
        &self,
        chat: i64,
        text: &str,
        media: Option<Upload>,
        reply: Option<i64>,
    ) -> Option<String> {
        let req = if let Some(upload) = media {
            let (api, key) = if upload.photo {
                ("sendPhoto", "photo")
            } else {
                ("sendVideo", "video")
            };
            let form = Form::new()
                .text("chat_id", chat.to_string())
                .text("caption", text.to_string())
                .part(key, upload.part);
            self.telegram(api)?.multipart(form)
        } else {
            let mut msg =
                json!({"chat_id":chat,"text":text,"link_preview_options":{"is_disabled":true}});
            if let Some(id) = reply {
                msg["reply_parameters"] =
                    json!({"message_id":id,"allow_sending_without_reply":false});
            }
            self.telegram("sendMessage")?.json(&msg)
        };
        let (_, v) = self.fetch(req, &[200]).await?;
        let mid = v["result"]["message_id"].as_i64()?;
        (v["ok"] == true && v["result"]["chat"]["id"].as_i64() == Some(chat) && mid > 0)
            .then(|| format!("tg:{chat}:{mid}"))
    }
    pub fn mastodon(&self, method: Method, path: &str) -> Option<RequestBuilder> {
        let cfg = self.cfg.masto.as_ref()?;
        #[cfg(not(test))]
        let origin = &cfg.origin;
        #[cfg(test)]
        let origin = &self.cfg.mock;
        Some(
            self.client
                .request(method, format!("{origin}{path}"))
                .bearer_auth(&cfg.token),
        )
    }
    pub async fn verify_account(&self) -> Option<()> {
        let (_, v) = self
            .fetch(
                self.mastodon(Method::GET, "/api/v1/accounts/verify_credentials")?,
                &[200],
            )
            .await?;
        (v["id"].as_str()? == self.cfg.masto.as_ref()?.id).then_some(())
    }
    async fn upload_mastodon(&self, media: Upload) -> Option<String> {
        let req = self
            .mastodon(Method::POST, "/api/v2/media")?
            .multipart(Form::new().part("file", media.part));
        let (status, v) = self.fetch(req, &[200, 202]).await?;
        let id = v["id"].as_str()?.to_string();
        if !decimal(&id) {
            return None;
        }
        let ready = |data: &Value| data["url"].as_str().is_some_and(|s| !s.is_empty());
        if status == 200 && ready(&v) {
            return Some(id);
        }
        // Poll only the read endpoint. Never repeat the media upload.
        for _ in 0..8 {
            sleep(Duration::from_millis(750)).await;
            let req = self.mastodon(Method::GET, &format!("/api/v1/media/{id}"))?;
            let (status, data) = self.fetch(req, &[200, 206]).await?;
            if data["id"] != id {
                return None;
            }
            if status == 200 && ready(&data) {
                return Some(id);
            }
        }
        None
    }
    pub async fn send_masto(
        &self,
        id: &str,
        text: &str,
        media: Option<Upload>,
        reply: Option<&Message>,
    ) -> Option<String> {
        self.verify_account().await?;
        let mut post = if let Some(m) = reply {
            // A manual answer never widens a private conversation's visibility.
            json!({"status":format!("@{} {}",m.sender,text),"in_reply_to_id":m.remote,"visibility":"direct"})
        } else {
            json!({"status":text,"visibility":"public"})
        };
        let attachment = if let Some(upload) = media {
            let mid = self.upload_mastodon(upload).await?;
            post["media_ids"] = json!([mid]);
            Some(mid)
        } else {
            None
        };
        let req = self
            .mastodon(Method::POST, "/api/v1/statuses")?
            .header("Idempotency-Key", id)
            .json(&post);
        let (_, v) = self.fetch(req, &[200]).await?;
        let status = v["id"].as_str()?;
        if !decimal(status)
            || v["account"]["id"] != self.cfg.masto.as_ref()?.id
            || v["visibility"] != post["visibility"]
        {
            return None;
        }
        if reply.is_some() && v["in_reply_to_id"] != post["in_reply_to_id"] {
            return None;
        }
        if let Some(mid) = attachment {
            if !v["media_attachments"]
                .as_array()?
                .iter()
                .any(|entry| entry["id"] == mid)
            {
                return None;
            }
        }
        Some(format!("mastodon:{status}"))
    }
}
