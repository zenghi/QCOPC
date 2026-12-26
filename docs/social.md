# 社交渠道桥与收件箱

> **主机暂停默认不会关闭独立桥的后台同步或 Telegram 自动回复。** 工作台暂停后仍可查阅消息，主机停止新的派工、同步和回复。若需让 Telegram 自动回复也遵循暂停，请配置下文的 `QCO_SOCIAL_CONTROL_PORT`。独立网页仍可操作。彻底停用时请停止渠道桥，已经发出的请求无法撤回。

`qcopc-social` 是可选的本机程序，默认关闭。Telegram 和 Mastodon 支持文本或单附件实发，微信公众号只支持添加草稿。密钥、收件箱和发送记录保存在运行程序的设备上。

本项目仅完成回环模拟验证。未连接真实平台，无法验证你的账号权限、内容合规、平台审核、网络可达性、限流或费用。请仅配置你获准操作的账号和讨论组，确认发送范围、素材权利、隐私义务和平台规则。启用发布后，符合条件的目标会真实上线。手工回复也会真实发出。

| 渠道 | 支持 | 边界 |
|---|---|---|
| Telegram Bot API | 频道文本、PNG 图片或 MP4 视频，私信和指定讨论组消息，人工回复或固定关键词私信回复 | 不扫描频道历史。评论须进入已关联讨论组，机器人必须能看到对应消息 |
| Mastodon | 公开嘟文、单附件、提及通知和直接回复 | 只读通知中的 mention，不能覆盖所有转发和评论。回复仅提及原作者，仍可能被实例管理员看到 |
| 微信公众号 | 独立页面将标题、纯文本和既有封面存入公众号草稿箱 | 不群发，不提交发布，不作为经营目标的实发回执 |

## 先在本机验证

在仓库根目录运行，需 Rust、Cargo 和 Python 3，无需平台密钥。

```bash
cargo build --locked --bin qcopc --bin qcopc-social
python3 -B tests/social.py -v
python3 -B tests/inbox.py -v
```

测试通过 Rust 测试可执行文件和一次性 SQLite 目录访问 Python 本机模拟平台。正式程序无法通过测试变量替换 Telegram 或微信服务地址。Mastodon 只接受你配置的 HTTPS 实例根地址。HTTP 客户端禁用代理、重定向和自动重试。

## 开启一个渠道

以下 Bash 示例仅适用于确认要接入平台时。仅在桥进程的终端设置平台凭证，主机和工作节点无需接触。各令牌独立生成并妥善保存，避免直接写入命令历史。程序只监听 `127.0.0.1`，默认端口 3912，可用 `QCO_SOCIAL_PORT` 调整。不要向公网转发收件箱。独立网页使用收件箱令牌。手机可以通过下文的主机接入方式操作，无需接触该令牌。

```bash
umask 077
export QCO_SOCIAL_ENABLE=1
read -rs -p '专用发布桥令牌，至少 32 位随机 ASCII ' QCO_PUBLISH_TOKEN && echo
export QCO_PUBLISH_TOKEN
# 需要读取、回复、同步或添加微信草稿时再开启收件箱
read -rs -p '独立收件箱令牌，至少 32 位随机 ASCII ' QCO_SOCIAL_INBOX_TOKEN && echo
export QCO_SOCIAL_INBOX_TOKEN
```

选择下列一组或多组配置。每个进程支持每个平台各一个账号。

### Telegram

通过官方 [BotFather](https://core.telegram.org/bots/tutorial) 创建专用机器人。把它加入频道，授予发布消息权限。只填频道数字 ID。如果需要同步评论，将机器人加入频道关联的讨论组，并按 [机器人消息可见性说明](https://core.telegram.org/bots/faq#what-messages-will-my-bot-get) 设置权限。启用讨论组同步会保存该组机器人可见的普通用户文字消息，不能保证只含频道评论。使用前请告知参与者并取得必要授权。

```bash
read -rs -p 'Telegram 机器人令牌 ' QCO_TG_BOT_TOKEN && echo
export QCO_TG_BOT_TOKEN
export QCO_TG_CHAT_ID='-1001234567890'
# 可选，更换为自己的讨论组数字 ID
# export QCO_TG_DISCUSSION_ID='-1002222222222'
```

同步调用 [getUpdates](https://core.telegram.org/bots/api#getupdates)，一次最多 25 条。不能与同一机器人的 webhook 或其他轮询程序并用，不会自动删除 webhook。使用专用机器人，因为同步会推进消费位置，消息类型筛选也会影响其他消费者。平台通常仅保留最近 24 小时未消费更新。程序只接收普通用户的文字和媒体说明，忽略机器人、转发、匿名发言、其他群与纯附件。群回复会显示给原群所有成员。

### Mastodon

选择可信实例，为指定账号取得用户访问令牌，按需授予 `read:accounts`、`read:notifications`、`write:statuses` 和 `write:media` 权限。请使用该实例返回的账号数字 ID。程序在读取通知和写入内容前检查 [verify_credentials](https://docs.joinmastodon.org/methods/accounts/#verify_credentials)。

```bash
export QCO_MASTODON_URL='https://实例域名'
export QCO_MASTODON_ACCOUNT_ID='数字账号ID'
read -rs -p 'Mastodon 账号访问令牌 ' QCO_MASTODON_TOKEN && echo
export QCO_MASTODON_TOKEN
```

首次只读取最近一批 [提及通知](https://docs.joinmastodon.org/methods/notifications/)，以后通过 `min_id` 增量同步，每轮最多 40 条。正文以纯文本展示，可能含平台 HTML 标记。时间是抓取时间。只对普通用户的提及开放人工回复，自动添加原作者用户名，不允许追加其他提及。只支持数字 ID 的兼容实例。

### 微信公众号

须具备 [新增草稿](https://developers.weixin.qq.com/doc/offiaccount/Draft_Box/Add_draft.html) 权限，提前上传有权使用的永久封面素材并记录其 `media_id`。按微信要求配置出口 IP 白名单。桥通过官方 `/cgi-bin/stable_token` 取得凭据，使用 `/cgi-bin/draft/add` 创建单篇草稿。图片链接、脚本和 HTML 不会按富文本解释。

```bash
export QCO_WECHAT_APP_ID='wx替换为自己的AppID'
export QCO_WECHAT_THUMB_ID='已上传的永久封面素材ID'
read -rs -p '公众号 AppSecret ' QCO_WECHAT_SECRET && echo
export QCO_WECHAT_SECRET
```

## 同步与操作

设置完成后，在同一终端运行 `./target/debug/qcopc-social`，访问 [本机收件箱](http://127.0.0.1:3912/)，输入收件箱专用令牌，点击「立即同步」。已配置公众号时可点「公众号草稿」填写标题和正文。收到草稿编号后请在公众号后台核对。遇到不明结果，先在平台核实，不要反复新建。

默认只在手动同步时访问消息接口。需要后台同步时，在启动前额外设置 `QCO_SOCIAL_SYNC_SECONDS=30`，范围为 10 至 3600 秒。启动后立即执行第一轮。网页定期刷新本地记录，关闭网页不会停止后台服务。

**自动回复另行授权**。可选环境变量 `QCO_TG_AUTO_REPLY` 只用于 Telegram 私信。以下配置会在同步过程中回复精确匹配「帮助」的私信，手动同步也生效。仅处理桥启动后收到、最近两分钟内、首次写入的普通用户私信。每个私聊 24 小时内最多自动尝试一次，不回复群、机器人、历史记录和近似匹配。不调用模型。撤销时移除变量并重启。

```bash
export QCO_TG_AUTO_REPLY='{"trigger":"帮助","reply":"请告诉我商品型号和你想了解的问题。"}'
```

### 让主机暂停同时限制 Telegram 关键词回复

默认保留独立运行模式。如需联动，在**渠道桥进程**启动前设置下列变量并重启。这里填主机的本地监听端口，默认 3000。渠道桥自身的监听端口是 `QCO_SOCIAL_PORT`，默认 3912。主机需同时启用下文的收件箱接入，且与渠道桥共用同一枚收件箱专用令牌。

```bash
export QCO_SOCIAL_CONTROL_PORT=3000
```

配置后，桥在每次符合条件的私信自动回复前，用 `QCO_SOCIAL_INBOX_TOKEN` 调用固定回环地址 `GET http://127.0.0.1:3000/api/inbox/permit`。检查不携带消息、聊天编号或平台密钥。只接受 HTTP 200 且正文为 `{"enabled":true}` 的批准。主机暂停、不可达、超时、令牌不匹配、重定向或响应异常时，原消息保留为待人工处理。恢复后不会补发旧消息。程序逐条检查，不缓存批准结果。

**联动只限制新的 Telegram 关键词自动回复。** 已获批准或在途的请求无法撤回。即使设置联动，桥仍可同步收件，独立网页仍可人工回复和保存公众号草稿。移除该变量后重启会恢复独立模式。

收件箱 API 统一使用 `Authorization: Bearer <QCO_SOCIAL_INBOX_TOKEN>`，写入请求使用 JSON。未设置该令牌时这些接口关闭。

| 接口 | 用法 |
|---|---|
| `GET /inbox?page=0` | 每页 50 条，可见 `items`、上次同步状态、周期与自动回复开关 |
| `POST /sync` | 发送 `{}`，单独检查各平台的 `failed` 和 `unconfirmed`，不会把一方失败当成双方成功 |
| `POST /inbox/{id}/reply` | 发送 `{"text":"收到"}`，只允许原消息对应的目标，每条只可发送一个回复，含用户名最多 500 字 |
| `POST /wechat/drafts` | 发送 `{"request_id":"新生成的标准小写UUID","title":"标题","content":"正文"}`，标题最多 64 字，正文最多 8000 字。仅返回 `draft_saved` 和 `media_id` |


## 从手机或主工作台处理消息

在运行 `qcopc` 的同一台设备上启动 `qcopc-social`。为主机进程设置现有老板令牌和与渠道桥完全相同的收件箱令牌。两个角色必须使用不同的随机令牌，至少 32 位可见 ASCII。只有配置完整并重启主机，首页和「设备与云」才会显示收件箱入口。无需为收件箱开启主机发布白名单，或在手机上保存平台密钥。

```bash
read -rs -p '已有老板登录令牌 ' QCO_TOKEN && echo
read -rs -p '与渠道桥相同的收件箱专用令牌 ' QCO_SOCIAL_INBOX_TOKEN && echo
export QCO_TOKEN QCO_SOCIAL_INBOX_TOKEN
export QCO_SOCIAL_PORT=3912
./target/debug/qcopc
```

沿用原来受保护的工作台地址登录。手机远程访问请使用可信私有网络或 HTTPS，保持渠道桥仅本机可见。主机只会访问固定的 `http://127.0.0.1` 和配置的端口，忽略系统代理，不跟随重定向。多租户请为每个主机实例单独分配桥、回环端口、令牌和数据库目录。

- 「刷新记录」只读取本机渠道桥的已有消息。「立即同步」才请求平台消息。若桥端已配置 Telegram 关键词规则，同步可能触发实际私信回复。
- 选择「回复」后核对原消息、平台和可见范围，再按「确认发送」。每条消息仅可回复一次。结果不明时请先到平台核对。
- 全局暂停后仍可读取本地记录，工作台不会发起新的同步或回复。**独立桥的后台同步和独立网页仍可用。仅设置 `QCO_SOCIAL_CONTROL_PORT` 时，主机暂停才会阻止新的 Telegram 关键词自动回复**。停止渠道桥才能一并停用。暂停前已经发出的请求无法撤回。
- 工作台只显示发送者简称和消息编号前六位。疑似含联系方式、密钥等敏感信息的正文会被隐藏，需到独立收件箱核实。筛查不能识别所有个人信息。可见正文仅供当前登录的老板查阅和回复，不进入主机账本、日报、通用委派和模型输入。主机不会转发底层聊天 ID、平台回执、平台错误正文或平台密钥。
- 微信公众号草稿仍在独立收件箱页面操作。工作台接口没有草稿提交权限。

工作台 API 使用老板登录令牌。以下为全部允许的路径，不支持额外查询参数或自定义平台目标。

| 接口 | 用法 |
|---|---|
| `GET /api/inbox` | 首批本地消息及最近同步状况 |
| `GET /api/inbox/page/{page}` | 每页 50 条，页码为 0 至 99999 的十进制整数 |
| `POST /api/inbox/sync` | 仅接收空 JSON 对象 `{}`，按渠道报告成功或失败 |
| `POST /api/inbox/{id}/reply` | 仅接收 `{"text":"收到"}`，ID 必须是本地消息对应的小写带连字符 UUID v4 |

## 将经营目标接到发布桥

在单独终端，使用原主机数据目录启动。先暂停旧目标，核实已发内容和回执。仅把实际配置的渠道加入白名单。以下示例同时启用两个渠道，必须将 `QCO_PUBLISH_SCOPES` 中的示例数字和域名替换成真实绑定，令牌不要放进这个 JSON。

| 主机绑定示例 | 必须与桥端对应的值 |
|---|---|
| `"Telegram":"tg:321:-10011:-10022"` | 机器人数字 ID、频道 ID、讨论组 ID。只填机器人令牌第一个冒号前的数字。未设置 `QCO_TG_DISCUSSION_ID` 时用 `tg:321:-10011:0` |
| `"Mastodon":"md:https://social.example.com:601"` | 实例 HTTPS 来源及 `QCO_MASTODON_ACCOUNT_ID`。来源不含末尾斜线，保留非默认端口。桥在操作前用 `verify_credentials` 核实登录用户 |

```bash
read -rs -p '老板登录令牌 ' QCO_TOKEN && echo
read -rs -p '与桥进程相同的发布桥令牌 ' QCO_PUBLISH_TOKEN && echo
export QCO_TOKEN QCO_PUBLISH_TOKEN
export QCO_PUBLISH_URL='http://127.0.0.1:3912/posts'
export QCO_PUBLISH_ACCOUNT='brand-01'
export QCO_PUBLISH_ALLOWLIST='Telegram,Mastodon'
export QCO_PUBLISH_SCOPES='{"Telegram":"tg:321:-10011:-10022","Mastodon":"md:https://social.example.com:601"}'
./target/debug/qcopc
```

只用一个渠道时，从白名单和账号映射中一起移除另一个渠道。需要 X 时，可同时配置 `QCO_X_BRIDGE_URL` 与独立的 `QCO_X_BRIDGE_TOKEN`，并在白名单和映射中加入 X。详见 [双桥配置](connectors.md)。社交渠道桥自身不接收 X 请求。

**审批与迁移**　先在未授权发布的目标检查文案。实发时新建目标，勾选自动发布，核对确认框中的公开标识、实际账号、商品和排期，再批准。选用制作节点时，素材完成后不会另行审图。若需要人工逐稿或逐图审批，请保持自动发布关闭。

`QCO_PUBLISH_ACCOUNT` 用作公开标识，限 48 字符。主机对默认桥地址、可选 X 专用桥地址和完整账号映射计算指纹。旧版指纹或变更后的绑定不匹配时，旧计划到执行时会保留为草稿。渠道退出白名单也会保留草稿。变更账号时一并更新公开标识和绑定，确认旧帖后再新建目标授权。单纯轮换密钥不会影响指纹。

主机向桥发送唯一的 `X-QCOPC-Scope` 请求头。桥会逐字核对该值与当前渠道配置，缺少、重复或不匹配时返回 HTTP 412，不调用平台。主机遇到无法确认的回执仍会标记为待核实。

主机按 [发布桥协议](connectors.md) 提交 `POST /posts`，任务 ID 与 `Idempotency-Key` 须为相同的标准小写 UUID。平台只收到 `draft.body` 和可选媒体。媒体格式为 `{"media":{"mime_type":"image/png","data_base64":"标准Base64"}}`，PNG 上限 2 MiB，MP4 上限 8 MiB。桥检查类型和文件头，不保证解码或平台兼容。Telegram 使用 [sendMessage](https://core.telegram.org/bots/api#sendmessage)、[sendPhoto](https://core.telegram.org/bots/api#sendphoto) 或 [sendVideo](https://core.telegram.org/bots/api#sendvideo)。Mastodon 使用 [媒体接口](https://docs.joinmastodon.org/methods/media/) 上传后检查处理状态，再通过 [statuses](https://docs.joinmastodon.org/methods/statuses/) 公开发帖。处理过慢时会中止，可能留下未使用的附件。

## 防重与数据管理

数据库为 `$QCO_DATA_DIR/social.sqlite`，默认在 `data/`。仅保存发送指纹、任务 ID、目标范围和回执，不保留上传的媒体与发送正文。**收件箱会持久保存收到的正文、用户标识、聊天和消息编号，数据库未加密**。限制本地目录和备份权限，按业务需要管理保留期限。删除或回滚记录会破坏去重和同步位置。

发送前提交一次持久化占位。同一任务、同一渠道范围和相同载荷再次请求只读原回执。改变内容、已在途或回执不明返回 HTTP 409。异常响应、超时或进程中断不会自动重发。Telegram 回执包含聊天和消息编号，Mastodon 回执包含状态编号。若无法判断，请先查平台记录及下列本地记录。确认已发布后再在主机补录真实回执。补录不会改写桥端占位。

```bash
sqlite3 -readonly "${QCO_DATA_DIR:-data}/social.sqlite" \
  "SELECT id,datetime(created,'unixepoch'),receipt FROM sends ORDER BY created DESC LIMIT 20"
```
