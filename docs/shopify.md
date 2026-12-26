# Shopify 新订单接入

`qcopc-shopify` 是一个独立的单店铺接收进程。它接收 Shopify 的 `orders/create` 通知，验证签名和店铺后，通过 [ERP 订单导入接口](erp.md)创建销售单。主服务会按库存整单预留或排队等待齐料。无需把负责人令牌交给接收进程。

默认关闭。已在回环网络中用模拟签名通知、真实接收进程和真实 QCOPC 主服务验证。未经线上店铺实单验证。首次接入请使用独立测试店和独立测试数据目录。

## 上线前确认

1. 在 **工厂与仓储** 为每个 Shopify 在售规格建立对应物料。SKU 区分大小写，必须与 ERP 精确一致。缺失或不匹配会阻止整单入库。
2. 在主服务设置独立的 `QCO_TOKEN` 和 `QCO_ERP_IMPORT_TOKEN`，两者分别使用至少 32 位随机可见 ASCII 字符。重启主服务。导入令牌只允许新建订单，不允许查询工作台、采购、盘点或发货。
3. 为同一台主机上的接收进程配置下表环境变量。通过服务管理器或机密管理工具提供密钥。不要把真实密钥写入仓库或命令行历史。
4. 使用运行包中的 `qcopc-shopify` 或 `qcopc-shopify.exe`。源码环境可以运行 `cargo run --release --locked --bin qcopc-shopify`。
5. 在 HTTPS 反向代理只开放下面的 POST 路径，原样转发请求体与 Shopify 请求头。不要将工作台、ERP 导入接口或其他路径一起暴露。关闭对通知原文、签名和请求头的记录，配置合理的流量限制。接收进程强制绑定回环地址。
6. 在已授权的 Shopify 应用中订阅 JSON 格式的 `orders/create`，目标为 `https://你的回调域名/webhooks/shopify/orders/create`。确保应用有店铺授予的订单读取与通知权限，按 Shopify 要求处理受保护客户数据。若使用应用配置文件，可在现有的 `[webhooks]` 配置下增加以下条目，并通过 Shopify 的应用发布流程启用。

```toml
[[webhooks.subscriptions]]
topics = ["orders/create"]
uri = "https://hooks.example.com/webhooks/shopify/orders/create"
```

| 接收进程环境变量 | 说明 |
| --- | --- |
| `QCO_SHOPIFY_SHOP` | 必填，店铺原始域名，例如 `example-shop.myshopify.com`。不加协议、端口或路径 |
| `QCO_SHOPIFY_SECRET` | 必填，该 webhook 订阅对应的签名密钥。应用订阅通常使用应用的 client secret。后台手动创建的 webhook 要核对其实际签名密钥 |
| `QCO_ERP_IMPORT_TOKEN` | 必填，和主服务的订单导入令牌一致，必须与 Shopify 密钥不同 |
| `QCO_SERVER` | 默认 `http://127.0.0.1:3000`。远程主服务使用受信任的 HTTPS 根地址 |
| `QCO_SHOPIFY_BIND` | 默认 `127.0.0.1:3015`，只允许回环 IP 和端口 |

## 写入的内容

- 只接收 `POST /webhooks/shopify/orders/create`。使用 `X-Shopify-Hmac-Sha256` 对应的标准 Base64 HMAC-SHA256 验证原始字节，再检查 `X-Shopify-Shop-Domain` 和 `X-Shopify-Topic`。请求体上限 2 MiB。签名覆盖正文，店铺和主题来自单独的头字段。建议为每家店使用独立应用和签名密钥，避免多个租户共用同一个信任边界。
- 仅用订单 `id`、可选 `order_number`、行项目 `sku` 和 `quantity` 生成 ERP 请求。检查 `test` 和 `cancelled_at` 以跳过测试订单及创建通知中已取消的订单。客户姓名、邮箱、地址、备注、支付资料、原始通知和签名均不发往 ERP，不由接收进程记录。
- 相同 SKU 合并后按编码排序，每单最多 32 种物料，每种最多 100 万件。一个无效明细会阻止整单写入。实物数量按件处理，不拆套装，不区分虚拟商品。请只对适合这种记账方式的店铺启用。
- 防重使用店铺域名和 Shopify 订单的稳定数字 ID，重投不会重复预留。ERP 单号采用 `SHP-店铺标识-订单编号-ID`。店铺短名超过 18 字符时改用摘要前缀。缺少订单编号时保留稳定 ID。相同 ID、不同明细的通知会被拒绝，需人工核对。
- 这是新单单向接入。订单创建不等同于付款成功。后续变更、取消、退款、发货及库存回写须单独处理。订阅上线前请确定这些事项由谁负责，避免与手工录单重复。

## 回执和排查

| HTTP 状态 | 含义与处理 |
| --- | --- |
| 200 | ERP 确认已登记，可能仍在待齐料。重复通知不会再次预留 |
| 204 | 已验证的测试单，或创建通知中已取消的订单，未登记 |
| 400 / 413 / 422 | 检查主题、JSON 结构、正文大小、单号冲突、数量或 SKU 建档情况 |
| 401 / 403 | 检查签名密钥、代理是否改写字节、店铺域名和订阅 |
| 502 / 503 | 检查 ERP 地址、导入令牌、可用性与回执。核对订单后再决定是否重送 |

桥在收到有效 ERP 回执前不会向正常订单返回成功。向 ERP 的一次请求最多等待 3 秒，不跟随重定向，不自动重试。接收进程没有持久化原始通知队列。请监控 Shopify 投递记录，失败后及时核对漏单，重送时保留原订单 ID。

本机回归验证使用以下命令，不需要真实店铺或密钥。

```sh
cargo build --locked --bin qcopc --bin qcopc-shopify
cargo test --locked --bin qcopc-shopify
python3 tests/shopify.py
```

参考 [Shopify 官方 webhook 文档](https://shopify.dev/docs/apps/build/webhooks) 和 [HTTPS 通知校验说明](https://shopify.dev/docs/apps/build/webhooks/subscribe/https)。
