use anyhow::{ensure, Context, Result};
use qcopc::{
    api::{routes, Tokens},
    connectors::Connectors,
    content::{PLATFORMS, SIM_BLOG},
    engine::Engine,
    store::Store,
};
use std::{env, net::SocketAddr, path::PathBuf};

fn secret(k: &str) -> Result<Option<String>> {
    let Some(raw) = env::var_os(k) else {
        return Ok(None);
    };
    let val = raw.to_str().context("令牌编码无效")?;
    ensure!(
        val.len() >= 32 && val.bytes().all(|b| b.is_ascii_graphic()),
        "{k} 至少需要 32 个随机可见 ASCII 字符"
    );
    Ok(Some(val.into()))
}

fn validate_access(addr: SocketAddr, has_owner: bool, channels: &[String]) -> Result<()> {
    ensure!(
        has_owner || addr.ip().is_loopback(),
        "非回环监听必须设置 QCO_TOKEN"
    );
    ensure!(
        has_owner || channels.is_empty(),
        "启用实发白名单必须设置 QCO_TOKEN，包括本机模式"
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let addr: SocketAddr = env::var("QCO_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()
        .context("QCO_BIND 格式应为 IP:端口")?;
    let tokens = Tokens {
        owner: secret("QCO_TOKEN")?,
        worker: secret("QCO_WORKER_TOKEN")?,
        erp: secret("QCO_ERP_IMPORT_TOKEN")?,
        vendor_demo: secret("QCO_SIM_VENDOR_TOKEN")?,
    };
    let allowed: Vec<String> = env::var("QCO_PUBLISH_ALLOWLIST")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    validate_access(addr, tokens.owner.is_some(), &allowed)?;
    ensure!(
        tokens.erp.is_none() || tokens.owner.is_some(),
        "外部订单导入须同时设置 QCO_TOKEN"
    );
    ensure!(
        secret("QCO_SOCIAL_INBOX_TOKEN")?.is_none() || tokens.owner.is_some(),
        "收件箱必须设置 QCO_TOKEN"
    );
    let mut bridges = Connectors::from_env()?;
    ensure!(
        (tokens.vendor_demo.is_some() && allowed == [SIM_BLOG])
            || allowed.iter().all(|v| PLATFORMS.contains(&v.as_str())),
        "发布白名单存在未知平台"
    );
    bridges.check_scopes(&allowed)?;
    if !allowed.is_empty() {
        ensure!(bridges.can_publish(), "请同时配置发布桥和令牌")
    }
    let mut path = env::var_os("QCO_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data"));
    let demo = tokens.vendor_demo.is_some();
    if demo {
        ensure!(
            addr.ip().is_loopback()
                && tokens.owner.is_some()
                && tokens.worker.is_none()
                && tokens.erp.is_none()
                && env::var_os("QCO_SOCIAL_INBOX_TOKEN").is_none()
                && env::var_os("QCO_NODES").is_none()
                && env::var_os("QCO_DATA_DIR").is_some_and(|s| !s.is_empty())
                && !path.join("qcopc.sqlite").exists(),
            "自动转介演练需单独的空数据目录、负责人令牌和回环监听，不能连接其他业务服务"
        );
        ensure!(
            allowed == [SIM_BLOG]
                && env::var("QCO_PUBLISH_ACCOUNT").as_deref() == Ok("sim-channel")
                && bridges.is_local_rehearsal()
                && secret("QCO_PUBLISH_TOKEN")?.is_some(),
            "自动转介演练仅允许本地模拟发布桥和指定模拟账号"
        );
        path.push("automatic-demo");
    }
    std::fs::create_dir_all(&path)?;
    let fleet = qcopc::fleet::Fleet::load(path.clone(), &mut bridges)?;
    let store = Store::open(&path.join(if demo {
        "simulation.sqlite"
    } else {
        "qcopc.sqlite"
    }))?;
    store.read(|l| fleet.check_registry(l, &bridges))?;
    let target = if allowed.is_empty() {
        String::new()
    } else {
        let account =
            env::var("QCO_PUBLISH_ACCOUNT").context("启用实发前需设置 QCO_PUBLISH_ACCOUNT")?;
        ensure!(
            [&tokens.owner, &tokens.worker]
                .into_iter()
                .flatten()
                .all(|token| !account.contains(token)),
            "账号标识不能含有访问令牌"
        );
        bridges.publish_target(&account)?
    };
    let mut app = Engine::new(store, bridges, allowed, target);
    app.referral_simulation = demo;
    app.fleet = fleet;
    app.recover_fleet(true).map_err(anyhow::Error::msg)?;
    app.recover_assignments(true).map_err(anyhow::Error::msg)?;
    app.recover(true).map_err(anyhow::Error::msg)?;
    let socket = tokio::net::TcpListener::bind(addr)
        .await
        .context("监听失败，检查 QCO_BIND 和端口占用")?;
    let bound = socket.local_addr()?;
    println!("QCOPC · http://{bound}");
    // Only the optional portable launcher opts in. Never open a server
    // unless this very process acquired the loopback listener.
    #[cfg(windows)]
    if bound.ip().is_loopback() && env::var("QCO_OPEN_BROWSER").as_deref() == Ok("1") {
        let _ = std::thread::spawn(move || {
            let _ = std::process::Command::new("explorer.exe")
                .arg(format!("http://{bound}/"))
                .status();
        });
    }
    if tokens.owner.is_none() {
        println!("仅本机访问，设置 QCO_TOKEN 可启用身份验证。")
    }
    if demo {
        tokio::spawn(app.clone().run_sim_statements());
        tokio::spawn(app.clone().run_sim_receipts());
    }
    tokio::spawn(app.clone().run());
    tokio::spawn(app.clone().run_assignments());
    axum::serve(socket, routes(app, tokens))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_required_for_publishing_even_on_loopback() {
        let local = "127.0.0.1:3000".parse().unwrap();
        let external = "0.0.0.0:3000".parse().unwrap();
        let channels = vec!["X".to_owned()];
        assert!(validate_access(local, false, &[]).is_ok());
        assert!(validate_access(local, false, &channels).is_err());
        assert!(validate_access(external, false, &[]).is_err());
        assert!(validate_access(local, true, &channels).is_ok());
        assert!(validate_access(external, true, &channels).is_ok());
    }
}
