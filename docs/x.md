# 可选的 X 纯文字发布桥

**默认关闭。启用并创建自动发布目标后，帖子会真实发到令牌对应的 X 账号，可能产生费用。** 这个示例仅通过本地模拟测试，未连接真实 X 账号，未实发。只想准备文案时，直接用工作台生成草稿即可。

> **暂停范围**　全局暂停会阻止新的主机发布操作，已发出的请求无法撤回。同时运行的独立社交渠道桥仍可后台同步。默认情况下，Telegram 关键词回复也会继续。需要联动时请参阅 [自动回复控制](social.md)。

## 使用前核对

- 仅使用本人或已明确授权的品牌账号。先在 X 开发者控制台确认应用拥有发帖权限、API 访问资格、费用、限额和适用规则。工作台的预算字段不会限制 X 的收费。
- 通过官方 [OAuth 2.0 用户授权流程](https://docs.x.com/fundamentals/authentication/oauth-2-0/authorization-code) 获取当前账号的用户访问令牌。创建帖子需要适用的用户权限，通常包括 `tweet.write`、`tweet.read`、`users.read`。请按 [创建帖子接口文档](https://docs.x.com/x-api/posts/create-post) 核实。应用级令牌和客户端密钥不能代替用户授权。示例不实现登录、刷新或自动续期。
- 确认商品描述、受众、价格和文字权利。遵守 [X 自动化规则](https://help.x.com/en/rules-and-policies/x-automation)、广告披露要求及当地法规。避免重复内容、批量骚扰和未经同意的自动提及。内置检查只能筛查部分风险，不能保证合规或平台接受。
- 每个 X 桥只对应一个账号。只发 `draft.body`，无图片、视频、首图、串帖或附件。标题、素材说明和商品字段不单独发送。若文案依赖图片或要人工审稿，请关闭自动发布。自动目标的合格稿可能在排期到达时直接发出。

## 本地验证

在项目根目录运行。测试使用临时回环端口、内存数据库和虚构令牌。

```bash
cargo test --locked --bin qcopc-x-bridge
```

## 确认要实发后再配置

主服务和桥应在同一台电脑上运行。先构建程序，再配置密钥。以下是 Bash 操作示例。请在密码管理器中生成独立、随机、至少 32 位的可见 ASCII 桥令牌。它应与 X 用户令牌、工作台登录令牌和节点令牌都不同。

```bash
cargo build --locked --release --bin qcopc --bin qcopc-x-bridge
```

**终端一** 启动发布桥。它只监听 `127.0.0.1:3911`。不要向公网开放或转发该端口。

```bash
read -rs -p '本地桥专用令牌 ' QCO_PUBLISH_TOKEN && echo
read -rs -p 'X OAuth 2.0 用户访问令牌 ' QCO_X_USER_TOKEN && echo
export QCO_PUBLISH_TOKEN QCO_X_USER_TOKEN
export QCO_X_ENABLE=1
./target/release/qcopc-x-bridge
```

**终端二** 启动工作台。以下示例只发布到 X，使用默认发布路由。先把 `98765` 换成获授权用户的 X 数字 ID。可通过官方 [GET /2/users/me](https://docs.x.com/x-api/users/get-my-user) 返回的 `data.id` 核实。不要填显示名称、用户名或用户访问令牌。即使只在本机运行，启用实发白名单也必须设置独立的 `QCO_TOKEN`。请使用至少 32 位随机可见 ASCII 字符作为老板登录令牌，再输入与终端一相同的桥令牌。X 用户令牌仅供终端一使用。若已有排期，先检查旧目标并暂停不希望发送的任务。已运行的工作台应先正常停止，再使用原数据目录和原有登录设置重启。

```bash
read -rs -p '老板登录令牌 ' QCO_TOKEN && echo
read -rs -p '本地桥专用令牌 ' QCO_PUBLISH_TOKEN && echo
export QCO_TOKEN QCO_PUBLISH_TOKEN
unset QCO_X_BRIDGE_URL QCO_X_BRIDGE_TOKEN
export QCO_PUBLISH_URL='http://127.0.0.1:3911/posts'
export QCO_PUBLISH_ACCOUNT='brand-x'
export QCO_PUBLISH_ALLOWLIST='X'
export QCO_PUBLISH_SCOPES='{"X":"x:98765"}'
./target/release/qcopc
```

### 与其他渠道共用工作台

主机可以同时使用默认发布桥和独立 X 路由。请按 [双桥配置示例](connectors.md) 设置主机。默认桥继续使用 `QCO_PUBLISH_URL` 和 `QCO_PUBLISH_TOKEN`，X 使用 `QCO_X_BRIDGE_URL=http://127.0.0.1:3911/posts` 和另一枚独立的 `QCO_X_BRIDGE_TOKEN`。专用桥失败后不会将帖子再发往默认桥。终端一中的 X 桥进程仍读取 `QCO_PUBLISH_TOKEN`，它的值须与主机的 `QCO_X_BRIDGE_TOKEN` 一致。主机的白名单和 `QCO_PUBLISH_SCOPES` 均需加入 X。只配置专用桥、未配置默认桥时无法开启实发。

### 审批与旧计划

`QCO_PUBLISH_ACCOUNT` 为公开的品牌标识，最长 48 字符。账号绑定由品牌标识、默认桥地址、可选 X 桥地址和完整的 `QCO_PUBLISH_SCOPES` 共同确定。先关闭自动发布检查示例文案，确认品牌和实际账号后新建纯文字目标。勾选自动发布，在确认框核对商品、`x:数字ID` 和排期再批准。通过质检后会按排期直接发送，需要逐稿审批时请保持自动发布关闭。

升级旧版、变更绑定或撤销 X 白名单后，与当前配置不符的待发任务到执行时会变为草稿。单纯轮换密钥不会改变绑定。先暂停并核实已有目标及回执，更换账号时同步更新品牌标识和实际用户 ID。需继续发布的草稿请新建目标并重新授权。

## 如何判断是否发出

桥接收工作台的 [发布请求](connectors.md)，校验本地 Bearer 令牌、平台 X、与任务 UUID 一致的 `Idempotency-Key` 和唯一的 `X-QCOPC-Scope: x:数字ID`。独立 SQLite 文件 `$QCO_DATA_DIR/x-bridge.sqlite` 默认位于 `data/`。程序在请求之前写入任务 ID、请求内容和时间。请限制目录访问权限并持续保留这份数据。删除、回滚或更换数据库可能破坏防重复记录。

每个新任务先在数据库记录目标账号和请求，再使用 X 用户授权向 `https://api.x.com/2/users/me` 发送 GET，超时为 4 秒。只有收到 HTTP 200、未包含错误且 `data.id` 与请求中的目标数字 ID 完全一致，才会继续。核验失败返回 HTTP 412，不会调用发帖接口。已经占位的任务不会自动再试，主机可能显示待核实。

核验通过后，程序向固定地址 `https://api.x.com/2/tweets` 发起一次 HTTPS POST，正文为 `{"text":"帖子正文"}`，只携带 X 用户授权。禁用代理、重定向和自动重试。收到 HTTP 201 及有效的 `data.id` 并成功保存后，工作台才能拿到成功回执。同一任务、同一账号和相同内容再次到达时只返回已保存的回执。改变账号或内容后复用同一 ID 会被拒绝。

**若结果未知，请先到 X 对应账号核对。** 断网、超时、限流、授权过期、响应不完整或进程中断后，桥不会自动重发。数据库里空的 `receipt_id` 表示进行中或结果未确认。可在桥的数据目录中只读查询任务 ID 和回执。

```bash
sqlite3 -readonly "${QCO_DATA_DIR:-data}/x-bridge.sqlite" \
  "SELECT job_id, datetime(created_at, 'unixepoch'), receipt_id FROM x_posts ORDER BY created_at DESC LIMIT 20"
```

确认已经发表后，可以在工作台补登真实帖子 ID。补登只更新工作台记录。只有确认没有发表、解决原问题并重新授权后，才考虑新建目标。不同任务 ID 不会按文案自动去重。
