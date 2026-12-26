# 企业网关、订阅与授权

`qcopc-hub` 是可选的单机企业网关。每家企业使用专属域名、前端登录令牌、后端令牌、主服务进程和数据目录。网关提供两种授权方式，可为不同企业分别选用 Stripe 订阅或签名离线授权。

**已验证范围** 包括本机多进程隔离、Stripe 格式的模拟签名事件、订阅到期和重启恢复。没有连接真实 Stripe 账号、创建收费项目或发生扣款。网关负责访问控制。收款、开票、退款、客户管理和订阅创建由 Stripe 等外部系统负责。

## 本机验证

```bash
cargo build --locked --bins
cargo test --locked --bin qcopc-hub
python3 tests/hub.py
```

测试使用随机回环端口和临时目录，启动两家企业的真实主程序及网关，验证跨企业令牌、同一请求标识下的独立数据、ERP 库存、过期读写、自动暂停、手动恢复、事件重放、撤销与重启。测试还会接入一个未启用鉴权的后端和一个模拟大响应的后端，验证拒绝无认证配置和超限提示。

## 部署顺序

1. 为每家企业分别运行 `qcopc`，使用同一版本的二进制文件。分别配置 `QCO_BIND=127.0.0.1:4101`、`QCO_DATA_DIR=/srv/qcopc/alpha` 和独立 `QCO_TOKEN`。第二家使用 4102 及另一个数据目录。例如使用不同系统账号和仅该账号可读写的目录。不要在企业间复用数据、密钥、发布账号或节点权限。
2. 在单独的网关进程中配置下列变量。示例域名、客户、订阅和价格 ID 必须替换为实际值。企业 ID 为 1 至 32 个小写字母或数字。域名只填小写主机名，端口为本机固定的主服务端口。网关不会按请求参数选择上游。
3. 网关仅监听 IPv4 回环地址。用可信 HTTPS 反向代理把两个企业域名及计费域名指向同一个网关端口，要求 TLS 站点与 `Host` 一致，保留 `Host`、`Origin`、`Authorization` 和原始 Stripe 请求体及签名头。拒绝未知域名，关闭缓存和 POST 重试，配置请求限速，日志省略请求体与机密请求头。不要公开各企业的主程序端口。
4. 用户只拿到所在企业网关的前端令牌。用浏览器访问该企业 HTTPS 地址登录。前端令牌和后端令牌均为至少 32 位随机可见 ASCII 字符。所有企业及角色使用不同令牌。把令牌注入相应进程的密钥环境，避免共享整套服务器环境变量。

```bash
export QCO_HUB_BIND=127.0.0.1:3900
export QCO_HUB_DATA_DIR=/srv/qcopc/billing
export QCO_HUB_TENANTS='[
  {"id":"alpha","host":"alpha.example.com","port":4101,
   "billing":{"provider":"stripe","customer":"cus_A","subscription":"sub_A","price":"price_team"}},
  {"id":"beta","host":"beta.example.com","port":4102,
   "billing":{"provider":"stripe","customer":"cus_B","subscription":"sub_B","price":"price_team"}}
]'
export QCO_HUB_BILLING_HOST=billing.example.com
export QCO_STRIPE_MODE=test
# 由密钥管理器注入下列五项。前端令牌只发给对应企业负责人。
# QCO_HUB_ALPHA_TOKEN          企业 A 登录令牌
# QCO_HUB_ALPHA_BACKEND_TOKEN  企业 A 主程序的 QCO_TOKEN
# QCO_HUB_BETA_TOKEN           企业 B 登录令牌
# QCO_HUB_BETA_BACKEND_TOKEN   企业 B 主程序的 QCO_TOKEN
# QCO_STRIPE_WEBHOOK_SECRET    本环境签名密钥，whsec_ 开头
./target/release/qcopc-hub
```

运行示例之前用 `cargo build --locked --release --bin qcopc --bin qcopc-hub` 构建。主服务和网关应分别启动。网关会拒绝重复的企业 ID、域名、端口、订阅及令牌。更换配置后重启网关。默认计费数据放在 `hub-data/hub.sqlite`，需单独备份。

## Stripe 订阅

在 Stripe 中创建订阅和 HTTPS 快照事件端点 `https://billing.example.com/billing/stripe`。订阅以下事件。

- `customer.subscription.created`
- `customer.subscription.updated`
- `customer.subscription.paused`
- `customer.subscription.resumed`
- `customer.subscription.deleted`

网关只接受 `QCO_STRIPE_MODE` 指定的 `test` 或 `live` 环境。上线前分别核对该环境的 webhook 密钥和全部计费 ID。请勿把测试环境公开给正式付费客户。参考 [Stripe Webhook 文档](https://docs.stripe.com/webhooks) 和 [订阅事件说明](https://docs.stripe.com/billing/subscriptions/webhooks)。

- 使用原始请求体和 `Stripe-Signature` 的 v1 签名，签名时间与服务器时间相差最多 300 秒。保持服务器时钟同步。请求体上限 512 KiB。SQLite 在同一次事务内记录事件标识和订阅状态。重复事件与旧事件无法延长权限。同秒冲突优先选择停用或较早截止。已删除的订阅不会重新启用，重新购买需切换到新订阅。
- 只有客户 ID、订阅 ID 和价格 ID 匹配，状态为 `active` 或 `trialing`，没有暂停收款并且有效期未满，才允许业务读写。试用和预定取消按较早日期截止。支持订阅项及旧版订阅对象中的 `current_period_end`。每家企业建议使用一个单价目订阅。
- 刚配置时为 `pending`。通过 Stripe 重送当前订阅的最新快照来初始化已有用户。漏发事件时请用 Stripe 控制台核对并重送。网关不会主动拉取订阅或发起扣款。
- 企业负责人可携带前端 Bearer 令牌请求本域名的 `GET /api/subscription`。返回企业 ID、授权来源、状态、有效期 Unix 秒数和 `active`。过期时仍可查看此摘要和使用紧急暂停。其余业务 API 返回 HTTP 402。未认证请求返回 401，未配置的域名返回 421。

## 签名离线授权

无需 Stripe 时，可把单家企业的 `billing` 改为以下结构。只使用离线授权时无需 Stripe 相关变量。

```json
{"provider":"license","serial":"L-001","expires_at":2100000000,"signature":"填入128位小写十六进制签名"}
```

由独立授权方在离线环境用 Ed25519 私钥签名。向网关提供 `QCO_HUB_LICENSE_PUBLIC_KEY`，值为 32 字节原始公钥的 64 位十六进制编码。私钥不得部署到网关。以下 Bash 示例假设已有私钥，使用 OpenSSL 3 针对示例企业签名，内容为 UTF-8，字段以 LF 分隔，末尾无换行。

```bash
printf 'qcopc-license-v1\nalpha\nalpha.example.com\nL-001\n2100000000' > grant.txt
openssl pkeyutl -sign -rawin -inkey issuer.pem -in grant.txt -out grant.sig
od -An -v -tx1 grant.sig | tr -d ' \n'
```

签名绑定企业 ID、域名、授权序列号和到期时间。篡改签名或授权字段会阻止启动。续费需重新签名并重启。离线模式依赖受信任的网关配置和时钟，无法防止掌控主机的管理员替换可信公钥或改动程序。

## 自动暂停与恢复

网关启动时立即检查各企业的授权，随后每 10 秒检查一次。Stripe 待初始化、失效、到期、撤销及离线授权过期时，网关会请求对应主程序全局暂停新派工。已暂停的主程序会直接确认，避免反复写库。**初次激活或续费不会自动恢复调度**。负责人应先核对积压的任务和已过发布时间，再在工作台选择“恢复全部”。

订阅失效、计费数据库暂时不可读或业务快照过大时，负责人仍可用本企业的前端 Bearer 令牌请求本域名的 `POST /api/emergency-pause`。使用 `Content-Type: application/json` 和空对象 `{}`。成功只返回 `{"paused":true}`。此接口不能恢复调度，也不返回任何业务数据。普通 `POST /api/pause` 仍须有效订阅。

请监控网关进程及自动暂停失败日志。网关先确认后端拒绝匿名访问，再使用该企业的独立后端令牌。后端不可达、版本不支持或认证不正确时，请管理员直接核对调度状态。网关运行期间会周期性重试。停机、网络异常、计费故障或检查间隔内无法保证立即停工。暂停无法撤回在途操作，也不控制其他独立桥服务或私网入口。需要严格截止时，请提前暂停并核验各关联服务。

## 权限边界

网关只代理已认证的老板业务 API。ERP 导入、节点和工作者接口不对老板开放。请为自动化和导入另设受控网络访问及独立权限。网关不提供企业内部员工分级、自动开通、跨主机调度或计费对账。

普通请求上限 64 KiB，紧急暂停请求上限 1 KiB，制作素材上传 JSON 上限 3 MiB，PNG/MP4 下载上限 8 MiB，业务 JSON 响应上限 32 MiB。响应超限返回 HTTP 507。此时上一次操作可能已经提交，请先核对实际结果，避免重复操作。必要时先紧急暂停，再由管理员备份并归档历史数据。
