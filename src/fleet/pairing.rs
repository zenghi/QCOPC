//! Owner-authorized enrollment. Invitations live only in this process. A node
//! receives its own random key once, after the ledger has accepted its digest.
use super::*;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};

const MAX_NODES: usize = 128;
const INVITE_TTL: i64 = 600;

#[derive(Clone)]
pub(super) struct Invitation {
    digest: [u8; 32],
    expires: i64,
    caps: Vec<String>,
    daily_limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    name: String,
    capabilities: Vec<String>,
    daily_limit: Option<u32>,
}

#[derive(Clone)]
pub(crate) struct Identity {
    pub name: String,
    pub(super) digest: [u8; 32],
}

impl Identity {
    // Recheck within the transaction, including when an owner has replaced
    // a computer with another one using the same name during an in-flight poll.
    pub(super) fn verify<'a>(&self, fleet: &'a Fleet, pool: &'a Pool) -> Validation<&'a Grant> {
        fleet
            .grant(pool, &self.name)
            .filter(|g| bool::from(self.digest.ct_eq(&g.digest)))
            .ok_or_else(|| "节点身份已撤销".into())
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | ".." | "本机")
        && name.chars().count() <= 40
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "._-".contains(c))
}

pub(super) fn valid_caps(caps: &[String]) -> bool {
    !caps.is_empty()
        && caps.len() <= CAPS.len()
        && caps
            .iter()
            .enumerate()
            .all(|(i, c)| CAPS.contains(&c.as_str()) && !caps[..i].contains(c))
}

fn random_key(prefix: &str) -> Validation<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "无法生成安全凭证")?;
    let mut key = String::from(prefix);
    for b in bytes {
        use std::fmt::Write;
        write!(key, "{b:02x}").unwrap();
    }
    Ok(key)
}

pub(super) fn fingerprint(token: &str) -> [u8; 32] {
    digest::digest(&digest::SHA256, token.as_bytes())
        .as_ref()
        .try_into()
        .unwrap()
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut all = headers.get_all(header::AUTHORIZATION).iter();
    let token = all.next()?.to_str().ok()?.strip_prefix("Bearer ")?;
    all.next().is_none().then_some(token)
}

impl Fleet {
    pub fn check_registry(
        &self,
        l: &Ledger,
        bridges: &crate::connectors::Connectors,
    ) -> Result<()> {
        ensure!(
            self.pairing || (self.grants.is_empty() && l.fleet.paired.is_empty()),
            "使用制作节点必须设置 QCO_TOKEN"
        );
        ensure!(
            self.grants.len() + l.fleet.paired.len() <= MAX_NODES,
            "节点数量超限"
        );
        for (name, g) in &l.fleet.paired {
            ensure!(
                valid_name(name)
                    && !self.grants.contains_key(name)
                    && valid_caps(&g.caps)
                    && g.daily_limit != Some(0)
                    && !bridges.sensitive(&json!(name))
                    && !self.grants.values().any(|other| other.digest == g.digest),
                "配对记录无效或与静态节点冲突，请检查 QCO_NODES 与数据目录"
            );
        }
        Ok(())
    }

    pub(super) fn grant<'a>(&'a self, pool: &'a Pool, name: &str) -> Option<&'a Grant> {
        self.grants.get(name).or_else(|| pool.paired.get(name))
    }

    pub(super) fn all<'a>(
        &'a self,
        pool: &'a Pool,
    ) -> impl Iterator<Item = (&'a String, &'a Grant)> {
        self.grants.iter().chain(pool.paired.iter())
    }

    fn offer(&self, pool: &Pool, input: Invite, t: i64) -> Validation<Value> {
        if !self.pairing {
            return Err("请先配置负责人令牌".into());
        }
        if !valid_name(&input.name) || self.grant(pool, &input.name).is_some() {
            return Err("制作节点名称无效或已被使用".into());
        }
        if !valid_caps(&input.capabilities) || input.daily_limit == Some(0) {
            return Err("请检查授权工具与每日上限".into());
        }
        let mut offers = self.invites.lock().unwrap();
        offers.retain(|_, i| i.expires > t);
        if self.grants.len() + pool.paired.len() + offers.len() >= MAX_NODES
            && !offers.contains_key(&input.name)
        {
            return Err("节点数量超限".into());
        }
        let code = random_key("qci_")?;
        let expires = t + INVITE_TTL;
        offers.insert(
            input.name,
            Invitation {
                digest: fingerprint(&code),
                expires,
                caps: input.capabilities,
                daily_limit: input.daily_limit,
            },
        );
        Ok(json!({"code":code, "expires":expires}))
    }

    fn redeem(&self, l: &mut Ledger, code: &str, t: i64) -> Validation<Value> {
        let hash = fingerprint(code);
        let mut offers = self.invites.lock().unwrap();
        let name = offers
            .iter()
            .find(|(_, i)| i.expires > t && bool::from(i.digest.ct_eq(&hash)))
            .map(|(n, _)| n.clone())
            .ok_or("接入码已失效")?;
        if !self.pairing
            || self.grant(&l.fleet, &name).is_some()
            || self.grants.len() + l.fleet.paired.len() >= MAX_NODES
        {
            return Err("无法接入设备".into());
        }
        let token = random_key("qcn_")?;
        // Consume before returning the token. On a failed write or lost response
        // the owner must issue a fresh invitation instead of replaying the old one.
        let offer = offers.remove(&name).unwrap();
        let grant = Grant {
            delivery_lock: Default::default(),
            digest: fingerprint(&token),
            daily_limit: offer.daily_limit,
            caps: offer.caps,
        };
        let result = json!({"name":name, "token":token, "capabilities":grant.caps});
        l.fleet.paired.insert(name.clone(), grant);
        l.log("", format!("设备 {name} 已接入"), "ok");
        Ok(result)
    }
}

impl Engine {
    pub(crate) fn node_identity(&self, headers: &HeaderMap) -> Option<Identity> {
        let digest = fingerprint(bearer(headers)?);
        self.store.read(|l| {
            self.fleet
                .all(&l.fleet)
                .find(|(_, g)| bool::from(g.digest.ct_eq(&digest)))
                .map(|(name, _)| Identity {
                    name: name.clone(),
                    digest,
                })
        })
    }
}

async fn invite(State(e): State<Engine>, Json(input): Json<Invite>) -> Response {
    if e.bridges.sensitive(&json!(&input.name)) {
        return response(Err("名称不得含凭证".into()));
    }
    response(e.store.read(|l| e.fleet.offer(&l.fleet, input, now())))
}

async fn join(State(e): State<Engine>, headers: HeaderMap, Json(_): Json<Retry>) -> Response {
    let denied = || {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"接入码已失效，请重新生成"})),
        )
            .into_response()
    };
    let Some(code) = bearer(&headers).filter(|c| c.len() == 68 && c.starts_with("qci_")) else {
        return denied();
    };
    let hash = fingerprint(code);
    // Missing and replayed codes should never clone or write the business ledger.
    if !e
        .fleet
        .invites
        .lock()
        .unwrap()
        .values()
        .any(|i| i.expires > now() && bool::from(i.digest.ct_eq(&hash)))
    {
        return denied();
    }
    match e.store.change(|l| e.fleet.redeem(l, code, now())) {
        Err(msg) if msg == "接入码已失效" => denied(),
        result => response(result),
    }
}

async fn revoke(
    State(e): State<Engine>,
    Path(name): Path<String>,
    Json(_): Json<Retry>,
) -> Response {
    let result = e.store.change(|l| {
        l.fleet.paired.remove(&name).ok_or("仅可移除已配对的设备")?;
        e.fleet.live.lock().unwrap().remove(&name);
        l.fleet.withdraw(&name);
        l.log("", format!("设备 {name} 已解除配对，原凭证已失效"), "warn");
        Ok(())
    });
    response(result.map(|_| e.snapshot()))
}

pub(super) fn routes() -> Router<Engine> {
    Router::new()
        .route("/api/fleet/invite", post(invite))
        .route("/api/fleet/revoke/{name}", post(revoke))
        .route("/api/node/join", post(join))
        .layer(DefaultBodyLimit::max(4096))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invitation() -> Invite {
        Invite {
            name: "studio".into(),
            capabilities: vec!["poster".into()],
            daily_limit: Some(8),
        }
    }

    #[test]
    fn expired_replaced_and_consumed_codes_are_rejected() {
        let fleet = Fleet {
            pairing: true,
            ..Default::default()
        };
        let mut l = Ledger::default();
        let issue = |pool: &Pool, t| {
            fleet.offer(pool, invitation(), t).unwrap()["code"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let expired = issue(&l.fleet, 1);
        assert!(fleet.redeem(&mut l, &expired, 601).is_err());
        let old = issue(&l.fleet, 700);
        let current = issue(&l.fleet, 710);
        assert!(fleet.redeem(&mut l, &old, 711).is_err());
        let join = fleet.redeem(&mut l, &current, 712).unwrap();
        assert!(fleet.redeem(&mut l, &current, 713).is_err());
        assert!(fleet.offer(&l.fleet, invitation(), 714).is_err());
        let name = "studio".to_string();
        let original = Identity {
            name: name.clone(),
            digest: fingerprint(join["token"].as_str().unwrap()),
        };
        assert!(original.verify(&fleet, &l.fleet).is_ok());
        l.fleet.paired.remove(&name);
        let replacement = issue(&l.fleet, 720);
        fleet.redeem(&mut l, &replacement, 721).unwrap();
        assert!(original.verify(&fleet, &l.fleet).is_err());
    }

    #[test]
    fn active_invites_share_the_registration_limit_and_expire() {
        let mut fleet = Fleet::default();
        let pool = Pool::default();
        assert!(fleet.offer(&pool, invitation(), 0).is_err());
        fleet.pairing = true;
        for n in 0..MAX_NODES {
            fleet
                .offer(
                    &pool,
                    Invite {
                        name: format!("node-{n}"),
                        ..invitation()
                    },
                    1,
                )
                .unwrap();
        }
        assert!(fleet.offer(&pool, invitation(), 600).is_err());
        assert!(fleet.offer(&pool, invitation(), 601).is_ok());
    }
}
