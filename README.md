# QCOPC · 一人公司经营工作台

**v0.2.0 商用试点版**。在手机或电脑上创建经营目标，由 Rust 主机安排不同设备起草文案、生成配图、渲染海报或短片。符合授权、库存、质检和排期条件的内容可自动交给发布桥。首页集中显示需要你处理的异常。

[多机调度](docs/fleet.md) · [设备界面](docs/nodes.png) · [手机界面](docs/mobile.png) · [宣发与获客](docs/media.png) · [模型接入](docs/connectors.md) · [API](CONTRACT.md)

![QCOPC 自动经营页，示例任务已验收，尚未对外发布](docs/overview.png)

## 三分钟体验

1. 从 [GitHub Actions](https://github.com/zenghi/QCOPC/actions/workflows/ci.yml) 选择成功的工作流，下载适合本机的运行包，先后解开 GitHub 外层 ZIP 和平台压缩包。Windows 双击 `Start-QCOPC.cmd` 或运行 `qcopc.exe`。Linux 和 Apple Silicon Mac 在解压目录执行 `./qcopc`。保留程序窗口。主程序包含网页和 SQLite，首次体验无需模型、平台账户或 Node.js。
2. 打开 [本机工作台](http://127.0.0.1:3000)，点 **体验示例**。系统为一款耳机执行库存核对、报价测算和 7 个渠道的文案任务。示例使用本机模板，不会向外发布。
3. 在 **销售与履约** 查看建议报价。成本 420 元，毛利底线 25%，客户出价 520 元，建议单价至少 560 元。库存 860 件扣除预留 200 件，能满足 500 件的询价。确认成交后可登记 28 万元订单。
4. 从 **宣发与获客** 导出内容，在 **通用委派** 生成经营日报。日报按首页待处理清单列出异常及编号，含制作受阻和等候节点。配置手机之前请先设置独立身份验证和私有 HTTPS 入口。
5. 打开 **工厂与仓储 → [转介对账演练](docs/erp.md#转介对账演练) → 合并模拟样例**，查看匿名咨询、厂商订单、佣金、退款和售后复查。演练只处理模拟数据，不计入经营收入。

要验证**无需逐笔导入**的流程，按[自动转介对账演练](docs/erp.md#自动转介对账演练)运行本地测试。模拟博客按排期接收含佣金披露的内容，模拟买家可直接下单或先咨询。模拟发布端按任务保存唯一回执。响应连续丢失时，工作台只读核实原文与首次发布时间，自动匹配此前的有效购买。模拟厂商重启后自动补送未确认的订单凭证，工作台可在重启后续读未完成的账单页，跟踪退款扣回与售后。多笔转化合并提现时，核对银行回单后按来源分摊手续费，汇总净佣金。[按篇制作费](docs/erp.md#按来源核对一次性制作费)只扣尚未分摊的部分。即使没有成交也能看到已发生的费用，缺归属凭证时会列出待核订单。此入口仅在隔离演练主机显示，无对外发布、交易或真实收入。

### 让 Agent 自动分工

- 一台电脑想直接出图，可按[本机制作说明](docs/studio.md)安装 Python、Playwright 和 Chromium，运行 `python3 node/local_studio.py`。Windows 装好依赖后也可双击 `Start-Studio.cmd`。有 FFmpeg 时可同时制作短视频。此模式使用独立数据目录和临时登录口令。
- **接入电脑**　设置主机负责人令牌 `QCO_TOKEN` 和可信私有 HTTPS 入口后，手机打开 **更多 → 设备与云 → 接入电脑**。在新电脑用 Python 3.10+ 启动 `Start-Node.cmd`（Windows）或 `Start-Node.command`（macOS、Linux），粘贴一次性接入码。无需重启主机。详见[配对和手动配置指南](docs/fleet.md)。
- **识别工具**　接入后自动检查本机 Ollama、LM Studio、AUTOMATIC1111、Chromium 和 FFmpeg。每台电脑报告获准工具和文案候选模型。也可显式配置兼容 API。新版节点每 5 秒发心跳，连续约 22 秒无心跳时收回执行权，有其他合适的电脑就自动接手。已发送给模型的请求可能仍会计费。
- **手机下达目标**　首次填写商品和渠道后选 **匹配在线工具**。下次选 **新建目标 → 沿用商品**，填本次公开宣发重点，核对商品、库存和渠道后派工。系统安排库存核对、报价、文案及所选素材。默认交付草稿，实发要为本次目标授权。手机可关闭网页，主机和节点应保持在线。
- **一个目标，分渠道交付**　例如同时选 Telegram、小红书和 X，在「本次按渠道授权自动发布」下只勾 Telegram。确认账号和预计排期后，Agent 会为三个渠道制作内容，仅向 Telegram 提交，小红书和 X 保留草稿。即使 X 已接入发布桥，也需要你为本次目标明确授权才会发送。详见[按渠道审批](docs/connectors.md#审批一个目标)。
- **限时促销**　在自动发布选项里填写「实发截止时间」。到点后主机停止向发布桥提交新请求，即使补货、重启或其他电脑刚接手完成制作，也只留草稿。此前提交的请求仍可能完成。留空则沿用原排期，不设截止时间。
- **多机派工**　主机会同时看整批任务和各台电脑剩余的每日额度。如果只有一台电脑能渲染海报，另有电脑能写文案，即使 AI 配图还在制作，也会尽量为海报留出额度。主机重启会收回旧执行权，保留已用次数，避免误扣工具评分。
- **断网补传**　主机与节点都更新后，成品上传中断或回执丢失时，节点最多补传两次原结果。补传不重新调用模型、不重复扣派工次数，也不触发重复发布。长时间离线仍按超时规则重新派工。
- 主机按能力、可用性和验收记录选机，失败时优先换机。同一设备上的各项工具独立计分。某项工具连续失败两次后冷却 60 秒，连续失败五次后停用该项，其他工具仍可接单。可从 **设备与云** 单独恢复故障工具。每个任务最多尝试三次。持续 180 秒缺少合适节点时，文案转本机模板，素材暂停待重试。可为每台设备设置每日派工上限。系统不会自行开通付费账户、租用电脑或远程执行任意命令。

![多机任务交付示例](docs/agents.png)

## 接入真实业务

| 业务 | 已实现 | 上线前还需确认 |
| --- | --- | --- |
| [社媒与收件箱](docs/social.md) | Telegram、Mastodon 文本和单附件发送、消息同步与手动回复，Telegram 固定关键词私信回复，微信公众号写入草稿箱 | 平台权限、真实账号、内容和素材授权。公众号仅写草稿 |
| [X 发布](docs/x.md) | 文字发布，提交前校验账号，独立回执去重 | 有发帖权限的用户令牌、配额与平台费用 |
| [自动宣发](docs/connectors.md) | 18 个渠道的差异化文案，排期、库存和标价校验，发布账号绑定，回执不明时停发该项 | 接入实发桥，明确每个目标的账号和渠道。自动发布不会逐张等待审图 |
| 通用委派 | 多模型拆解、起草、复核和一次返工，可用于开发、调研、文档及运营文字任务 | 提供模型和验收要求。不会自动运行生成的代码、联网查证或核实所有宣传依据 |
| [工厂与仓储](docs/erp.md) | 单仓多物料订单、自动预留、缺料排队、补货建议、采购、分批到货、出库流水 | 实物和采购需如实登记。经营目标的库存、报价和回款快照与仓储账本分开管理 |
| [Shopify](docs/shopify.md) | 接收并校验店铺新订单通知，按单号防重，自动转仓储销售单 | 测试店联调、SKU 映射、退款、变更和取消的对账流程 |
| [企业网关](docs/hub.md) | 每企独立域名、进程、令牌和存储，Stripe 订阅事件、离线签名授权、到期暂停 | 自备 HTTPS、订阅签约及收款服务，单企业目前为负责人权限，未提供员工分级 |
| [升级](docs/update.md) | 检查签名、定时下载暂存、防回退、备份和离线替换主程序 | 自建签名更新源。安装时需停机确认，其他组件独立升级 |

**可生成文案的 18 个渠道** 包括小红书、抖音、哔哩哔哩、微博、X、亚马逊、拼多多、视频号、微信公众号、快手、淘宝、京东、YouTube、Instagram、TikTok、1688、Telegram 和 Mastodon。内置实发范围以表格为准，其余渠道可导出或接入获授权的发布桥。电商商品上架、交易收款、广告投放和物流下单尚未打通。

## 试点与数据安全

- 本版本使用本地模拟接口验证模型、社媒、订单和订阅流程。Chromium 和 FFmpeg 测试采用真实本地进程。尚未完成真实客户账号、外网多机环境、真实支付或大规模负载验证。先在独立试点环境跑通接单、故障重派、发布核实、数据恢复和停用流程。
- 主服务默认监听 `127.0.0.1:3000`，可用 `QCO_BIND` 修改。无令牌模式只适合个人独占机器。配置远程访问、制作节点、实发、收件箱或 ERP 导入时应使用至少 32 个随机可见 ASCII 字符的 `QCO_TOKEN`，所有角色使用不同凭证。只通过私有网络和 HTTPS 访问。经营预算仅作记录，实际费用请在各服务商设置限额。
- **全局暂停** 阻止主机新派工，已提交的外部请求可能继续执行。启用 Telegram 自动回复时建议同时设置 `QCO_SOCIAL_CONTROL_PORT`，使每条自动回复先向主机查询许可。独立桥、外部导入进程和主机的生命周期分开管理。彻底停用请同时停掉这些服务。
- `QCO_DATA_DIR` 默认是当前目录下的 `data/`。每个企业使用单独目录、系统账户和密钥。文件含业务原文、图片和中间稿，请限制访问并使用加密磁盘。一个目录只运行一个主服务。主账本采用 SQLite 单写入和整体快照，日志保留最近 500 条，适用于小规模试点。主账本超过 16 MiB 或含预计交付内容超过 24 MiB 时限制新增记录，为收尾和急停保留空间。独立文件和社媒库另计。此版本没有自动归档，使用前请规划容量和备份。
- **升级或恢复前** 先暂停派工，核对在途请求并关闭各服务，备份所有数据目录、发布记录和配置。保存明确的实发渠道名单或截止时间后，不支持相应规则的旧版主机将无法打开该账本，以免误发。恢复旧备份后先禁用实发并核实平台回执，避免重复操作。v0.2 需要重新配置实发账号范围，旧授权指纹不匹配的排期转为草稿。恢复调度前请检查积压排期，仍在授权期内或未设截止时间的任务可能马上发出。

## 从源码运行

安装稳定版 [Rust](https://rustup.rs/) 和 C 编译工具链。Windows 可用 Visual Studio Build Tools，Linux 可用 GCC 或 Clang，macOS 可用 Xcode Command Line Tools。

```sh
git clone https://github.com/zenghi/QCOPC.git
cd QCOPC
cargo run --locked --release --bin qcopc
```

## 测试与打包

基础测试使用临时目录和回环网络。需要 Python 3、OpenSSL 3 和 Rust。可选的浏览器及媒体测试还需 Python Playwright、Chromium、中文字体、FFmpeg 和 ffprobe。

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo build --locked --bins
for t in smoke workers bridge assignments fleet pairing node_auto erp referrals auto_referrals merchant_recovery partner_sync withdrawals capacity shopify hub update social inbox
do
  python3 -B tests/$t.py || exit 1
done

# 浏览器、单机启动与媒体
python3 -B tests/browser.py
python3 -B tests/emergency_browser.py
python3 -B tests/fleet_browser.py
python3 -B tests/referrals_browser.py
python3 -B tests/auto_referrals_browser.py
python3 -B tests/publisher_recovery.py
python3 -B tests/receipt_browser.py
python3 -B tests/receipt_alerts.py
python3 -B tests/receipt_review_browser.py
python3 -B tests/withdrawals_browser.py
python3 -B tests/studio.py
QCO_TEST_MEDIA=1 python3 -B tests/fleet.py
python3 -B tests/campaign.py
python3 -B tests/paired_flow.py

# 原生运行包，解包验证推荐 Python 3.12+
cargo build --release --locked --bins
python3 scripts/package.py
python3 tests/package.py
```

运行包包含七个 Rust 程序、制作节点、说明和截图，未包含运行数据、平台凭证或外部制作工具。校验文件在 `target/packages/`。[GitHub Actions](https://github.com/zenghi/QCOPC/actions/workflows/ci.yml) 在 Windows、Linux、macOS 原生构建并解包测试，产物保留 14 天。
