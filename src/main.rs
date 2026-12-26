use anyhow::{ensure, Context, Result};
use qcopc::{
    api::{routes, Tokens},
    connectors::Connectors,
    content::PLATFORMS,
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
#[tokio::main]
async fn main() -> Result<()> {
    let addr: SocketAddr = env::var("QCO_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3000".into())
        .parse()
        .context("QCO_BIND 格式应为 IP:端口")?;
    let tokens = Tokens {
        owner: secret("QCO_TOKEN")?,
        worker: secret("QCO_WORKER_TOKEN")?,
    };
    ensure!(
        tokens.owner.is_some() || addr.ip().is_loopback(),
        "非回环监听必须设置 QCO_TOKEN"
    );
    ensure!(
        tokens.worker.is_none() || tokens.worker != tokens.owner,
        "工作节点与所有者必须使用不同的令牌"
    );
    let bridges = Connectors::from_env()?;
    let allowed: Vec<String> = env::var("QCO_PUBLISH_ALLOWLIST")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    ensure!(
        allowed.iter().all(|v| PLATFORMS.contains(&v.as_str())),
        "发布白名单存在未知平台"
    );
    if !allowed.is_empty() {
        ensure!(bridges.can_publish(), "请同时配置发布桥和令牌")
    }
    let path = env::var_os("QCO_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data"));
    std::fs::create_dir_all(&path)?;
    let app = Engine::new(Store::open(&path.join("qcopc.sqlite"))?, bridges, allowed);
    app.recover(true).map_err(anyhow::Error::msg)?;
    let socket = tokio::net::TcpListener::bind(addr)
        .await
        .context("监听失败，检查 QCO_BIND 和端口占用")?;
    println!("QCOPC · http://{}", socket.local_addr()?);
    if tokens.owner.is_none() {
        println!("仅本机访问，设置 QCO_TOKEN 可启用身份验证。")
    }
    tokio::spawn(app.clone().run());
    axum::serve(socket, routes(app, tokens))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
