// WeChat's draft API writes to an account's draft box; this is not a publication.
use super::*;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Article {
    request_id: String,
    title: String,
    content: String,
}

impl Bridge {
    async fn create_draft(&self, a: &Article) -> Option<String> {
        let cfg = self.cfg.wechat.as_ref()?;
        #[cfg(not(test))]
        let origin = "https://api.weixin.qq.com";
        #[cfg(test)]
        let origin = &self.cfg.mock;
        let token_request=self.client.post(format!("{origin}/cgi-bin/stable_token"))
            .json(&json!({"grant_type":"client_credential","appid":cfg.app_id,"secret":cfg.secret,"force_refresh":false}));
        let (_, auth) = self.fetch(token_request, &[200]).await?;
        let token = auth["access_token"].as_str()?;
        if token.is_empty() || !auth["errcode"].is_null() && auth["errcode"] != 0 {
            return None;
        }
        let html = a
            .content
            .lines()
            .map(|s| {
                format!(
                    "<p>{}</p>",
                    s.replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                )
            })
            .collect::<String>();
        let request=self.client.post(format!("{origin}/cgi-bin/draft/add")).query(&[("access_token",token)])
             .json(&json!({"articles":[{"title":a.title,"content":html,"thumb_media_id":cfg.thumb,"need_open_comment":0}]}));
        let (_, res) = self.fetch(request, &[200]).await?;
        let id = res["media_id"].as_str()?;
        if !res["errcode"].is_null() && res["errcode"] != 0
            || id.is_empty()
            || id.len() > 512
            || id.contains(token)
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return None;
        }
        Some(id.to_owned())
    }
}

pub async fn create(State(s): State<Arc<Bridge>>, input: Input<Article>) -> Http<Json<Value>> {
    let cfg = s.cfg.wechat.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    let Json(article) = input.map_err(|_| BAD)?;
    let uuid = Uuid::parse_str(&article.request_id).map_err(|_| BAD)?;
    if uuid.is_nil()
        || uuid.to_string() != article.request_id
        || article.content.chars().count() > 8000
        || article.title.chars().count() > 64
        || article.title.contains(['\r', '\n'])
        || [&article.title, &article.content]
            .iter()
            .any(|x| x.trim().is_empty() || s.cfg.leaks(x) || qcopc::content::contains_private(x))
    {
        return Err(BAD);
    }
    let key = format!("wechat:{uuid}");
    let scope = format!("wechat:{}", cfg.app_id);
    let digest = serde_json::to_vec(&(&article, &cfg.thumb)).map_err(|_| BAD)?;
    let media_id = if let Some(saved) = s.db.reserve(&key, &scope, &digest)? {
        saved
    } else {
        let fresh = s.create_draft(&article).await.ok_or(UPSTREAM)?;
        s.db.confirm(&key, &fresh)?;
        fresh
    };
    Ok(Json(json!({"draft_saved":true,"media_id":media_id})))
}
