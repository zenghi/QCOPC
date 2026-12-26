# 模型与发布桥

默认只在本机生成草稿。初次使用建议保持所有连接变量未设置，先验证商品信息、文案和质检结果。下面是两项独立能力，可以单独开启。

## 用多个模型优化文案

在运行主服务的机器配置。以下 Bash 示例使用保留的示例域名，请换成获准处理商品信息的服务。两个供应商都需提供兼容 OpenAI Chat Completions 的接口，网页聊天账户本身不代表有 API 权限或余额。

```bash
read -rs -p '主模型 API 密钥 ' WRITER_KEY && echo
read -rs -p '备用模型 API 密钥 ' BACKUP_KEY && echo
export WRITER_KEY BACKUP_KEY
export QCO_MODELS='[
  {"label":"主笔","base_url":"https://writer.example.com/v1","model":"writer-model","key_env":"WRITER_KEY"},
  {"label":"备用","base_url":"https://backup.example.com/v1","model":"backup-model","key_env":"BACKUP_KEY"}
]'
cargo run --locked --bin qcopc
```

- `key_env` 只填变量名。将密钥保存在主机的密钥管理器或进程环境中。界面只显示 `label`，请用唯一、非敏感的名字。
- 模型密钥须与老板、节点、发布桥和 X 用户令牌分别独立。不同来源的服务必须使用独立密钥。同一协议、主机名和端口下的多个模型可共用该供应商的密钥。
- `base_url` 会自动补上 `/chat/completions`，也支持已含该后缀的完整地址。使用 HTTPS，仅回环地址允许 HTTP。禁止重定向、URL 内嵌身份信息、查询参数和片段。未启用系统代理。
- 新目标启用模型后，可用的外部模型按数组顺序逐一尝试。每次最多 25 秒，调度器对整次优化另有限时。超时、服务报错或格式缺失会尝试下一个模型。所有模型都不可用时，主服务保留本地草稿。模型文案仍要接受本地质检。
- 发给模型的内容限于平台、商品名、卖点、受众、售价（分）和初稿。每次切换可能把同样的信息交给另一家供应商，并产生额外费用。不要在这些字段中放客户资料、成本、联系人或密钥。经营预算不会限制供应商的 API 账单。
- 模型应返回非流式 `choices[0].message.content`，内容为 JSON 字符串，含非空的 `title`、`body`、`asset`、`kind`。素材字段描述需准备的内容，不包含自动生成或上传的媒体文件。

## 连接自己的发布桥

需要自行部署一个能调用目标平台官方授权接口的服务。平台账号授权、素材准备、审核和最终提交由发布桥负责。电商渠道仅提交上架文案，价格、可售库存与店铺授权须在桥端核实。请先在测试账号验证，再逐一放开平台。

```bash
export QCO_PUBLISH_URL='https://bridge.example.com/posts'
read -rs -p '老板登录令牌 ' QCO_TOKEN && echo
read -rs -p '发布桥专用令牌 ' QCO_PUBLISH_TOKEN && echo
export QCO_TOKEN QCO_PUBLISH_TOKEN
export QCO_PUBLISH_ACCOUNT='brand-01'
export QCO_PUBLISH_ALLOWLIST='微博,X'
cargo run --locked --bin qcopc
```

请将 `QCO_PUBLISH_ACCOUNT` 改成可公开的账号标识，可用汉字、字母、数字和 `@._-`，最长 48 字符。该标识会显示在界面中。更换品牌或平台账号时必须更换此标识。旧排期到点后会核对该标识和发布桥地址的指纹，发生变化时保留草稿。工作台无法自动发现桥后方更换了账号或令牌。请先暂停旧目标，再同步变更账号标识与桥端配置。


启用实发白名单后，本机也必须设置老板登录令牌 `QCO_TOKEN`，至少使用 32 位随机可见 ASCII 字符。老板、工作节点、发布桥和 X 用户的令牌须各不相同。发布地址与令牌必须成对配置。建议独立生成至少 32 位随机令牌。渠道按工作台中的名称填写，用英文逗号分隔。只有进入白名单且在创建目标时显式开启实发的任务，才会在质检通过、排期到达后发出请求。关闭该目标或全局暂停可阻止后续调度，已经发出的请求无法撤回。

主服务向配置的完整地址发送一次 POST，使用 `Authorization: Bearer <桥令牌>`、`Content-Type: application/json` 和 `Idempotency-Key: <job_id>`。请求体示例仅用于说明协议。

```json
{
  "job_id": "example-job-001",
  "platform": "微博",
  "product": "演示样品",
  "draft": {
    "title": "样品细节",
    "body": "展示样品的外观细节。",
    "asset": "一张有使用授权的样品近照",
    "kind": "图文"
  }
}
```

桥端应校验令牌、渠道与目标账户，并在调用平台前持久化幂等键。遇到相同键和相同内容时只查询原操作。若同一键的内容变化，应拒绝。平台已确认成功后才返回 HTTP 200 或 201 及以下 JSON。

```json
{"published":true,"receipt_id":"post-001"}
```

回执 ID 为 1 至 160 位 ASCII 字母、数字、点、下划线、冒号或连字符。请使用可核对的非敏感 ID。禁止返回访问令牌或临时下载链接。HTTP 202、仅入队、缺少回执、歧义响应和超时均不能标为成功。明确未发布可返回 `{"published":false}`。

主服务不跟随重定向，不自动重发。超时为 20 秒，响应体最大 128 KiB。没有有效成功回执时，任务保留待核查状态。请先用任务 ID 在桥端核对请求，再到平台检查实际帖子，避免重复发布。已确认实发的任务可以人工补登有效回执，补登不会再发请求。主服务只展示固定错误提示，不展示上游错误正文。

## 本机验证

```bash
cargo test --locked --lib connectors::tests
```

测试在回环地址启动临时 HTTP 服务，使用虚构内容和令牌，不调用外部模型或平台。配置变更需重启主服务。多机部署请参阅 [工作节点指南](worker.md)。
