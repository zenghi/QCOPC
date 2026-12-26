# 多台电脑协作文案、海报和短片

一台常在线主机运行 `qcopc`，保存经营目标、排期和成品。其他电脑或云主机运行 `node/qcopc_node.py`，主动向主机领取自己能做的任务。负责人从手机浏览器就能新建目标、看进度、预览素材和停用设备。节点无需开放入站端口。

例如同时选择小红书、微博，勾选节点文案，再选「商品海报 · AI 背景」。主机会拆出两项文案、一项背景图和一项海报制作。文案与配图可以并行。背景图通过检查后，排版机接着制作海报。**同一目标的渠道共用一份最终素材**。需要不同构图或不同语言的海报时，请分别建目标。

| 能力 | 适合的设备 | 所需工具 |
| --- | --- | --- |
| `copy` | 办公电脑、云主机 | Python 和兼容 Chat Completions 的文本模型服务 |
| `illustrate` | 有图像模型服务的电脑或云主机 | Python 和兼容 Images 或 AUTOMATIC1111 的出图接口 |
| `poster` | 美工电脑、云主机 | Python、Playwright、Chromium、中文字体 |
| `video` | 剪辑电脑、云主机 | 海报工具及含 libx264 编码器的 FFmpeg |

只需要在其他机器上运行内置文案模板时，可以使用 [轻量文案节点](worker.md)。它运行 `qcopc-worker`，使用独立的 `QCO_WORKER_TOKEN`。下文的制作节点按设备分配不同令牌，使用 `QCO_NODES` 和 Python 程序。

## 先做一张本机海报

只需一台电脑、两个终端和浏览器。以下 Bash 命令在解压后的运行包目录执行。源码用户先运行 `cargo build --locked --bin qcopc`，再把主服务命令替换为 `./target/debug/qcopc`。Windows 使用 `qcopc.exe`，Python 命令可按安装情况改用 `py -3`。

**终端一，配置主机。** 在密码管理器中生成两串不同的随机可见 ASCII 字符，每串至少 32 位，不含空格。第一串只用于负责人登录，第二串只给海报机。示例使用单独的数据目录，避免和现有业务混在一起。

```bash
export QCO_BIND='127.0.0.1:3000'
export QCO_DATA_DIR='./demo-fleet-data'
export QCO_NODES='[{"name":"studio","key_env":"QCO_NODE_KEY_STUDIO","capabilities":["poster"]}]'
read -rs -p '负责人令牌 ' QCO_TOKEN && echo
read -rs -p '海报机令牌 ' QCO_NODE_KEY_STUDIO && echo
export QCO_TOKEN QCO_NODE_KEY_STUDIO
./qcopc
```

**终端二，运行海报机。** 将 `node/qcopc_node.py` 和 `node/studio.html` 放在同一目录。建议在 Python 3.10 或更新版本的独立虚拟环境内安装依赖。系统已有可用的 `chromium` 时可以省略安装浏览器的命令。

```bash
python3 -m pip install playwright
python3 -m playwright install chromium
export QCO_SERVER='http://127.0.0.1:3000'
export QCO_CAPS='poster'
read -rs -p '海报机令牌 ' QCO_NODE_TOKEN && echo
export QCO_NODE_TOKEN
python3 node/qcopc_node.py
```

**浏览器，检查交付。**

1. 打开 [本机工作台](http://127.0.0.1:3000)，输入负责人令牌。进入「设备与云」，确认 `studio` 已在线且「商品海报」能力可用。手机端入口在「更多」。
2. 选择「新建目标」，可点「填入示例」。先保留一个渠道，在「多机协作」中选择「商品海报 · 商品图或排版」，按需上传一张有权使用的图片。保持自动发布关闭。
3. 点「创建并派工」，在「Agent 调度」或「宣发与获客」查看制作进度。任务交付后点「查看素材 → 保存素材」。文案在对应的渠道卡片中。
4. 到「设备与云」查看验收次数。关闭浏览器不影响运行。主机和节点进程需保持在线，按 Ctrl+C 可停止相应进程。

以上流程使用内置文案模板和本地排版，无需外部 AI 服务或发布账号。

## 增加电脑、云主机和手机

1. 主机可继续监听回环地址，由同机反向代理提供可信的 HTTPS 根地址。限制在受控私网内，保留 `Host` 和 `Authorization` 请求头，关闭 POST 自动重试。代理需允许制作节点提交最多 12 MiB 的请求体，其中包括 Base64 编码开销。
2. 在主机设置下列 `QCO_NODES`，并为三个 `key_env` 分别设置不同令牌。保留原有 `QCO_TOKEN` 和数据目录，重启主服务使注册表生效。只部署自己有工具的节点。
3. 各机器复制同版本的 `node/` 目录，将 `QCO_SERVER` 改成主机的完整 HTTPS 根地址，如 `https://desk.example.com`。填写本机的 `QCO_NODE_TOKEN` 和 `QCO_CAPS`，按下一节配置本机工具后运行 `python3 node/qcopc_node.py`。
4. 手机用浏览器打开同一根地址，用负责人身份登录。主机离线期间无法通过手机派工。跨机器连接时，`127.0.0.1` 代表当前设备自身。

```bash
export QCO_NODES='[
  {"name":"copy-01","key_env":"QCO_NODE_KEY_COPY","capabilities":["copy"]},
  {"name":"gpu-01","key_env":"QCO_NODE_KEY_GPU","capabilities":["illustrate"]},
  {"name":"studio","key_env":"QCO_NODE_KEY_STUDIO","capabilities":["poster","video"]}
]'
read -rs -p '文案机专用令牌 ' QCO_NODE_KEY_COPY && echo
read -rs -p '配图机专用令牌 ' QCO_NODE_KEY_GPU && echo
read -rs -p '排版机专用令牌 ' QCO_NODE_KEY_STUDIO && echo
export QCO_NODE_KEY_COPY QCO_NODE_KEY_GPU QCO_NODE_KEY_STUDIO
```

主机最多注册 128 个节点。名称不能重复，限 1 至 40 个字母、汉字、数字、点、下划线或连字符，保留 `本机`、`.`、`..`。令牌变量名以 `QCO_NODE_KEY_` 开头。节点使用令牌识别身份，无需再指定名称。停用后若要永久撤销访问，请在主机删除该注册项或轮换密钥并重启。

## 每台设备如何选择工具

各节点先在独立终端设置以下共同参数，再选择对应的能力配置。每个节点只能申请主机允许的能力或其子集。一个节点同一时刻只处理一项任务。需要并行运行多个工具时，可以为不同进程注册不同身份。

```bash
export QCO_SERVER='https://desk.example.com'
read -rs -p '这台设备的专用令牌 ' QCO_NODE_TOKEN && echo
export QCO_NODE_TOKEN
```

### 文案机

设置模型的完整 POST 地址和真实模型名。以下示例假设本机已有兼容服务。工具需要密钥时才设置 `QCO_TEXT_KEY`。本地服务无需认证时可留空。

```bash
export QCO_CAPS='copy'
export QCO_TEXT_URL='http://127.0.0.1:11434/v1/chat/completions'
read -r -p '已安装的模型名 ' QCO_TEXT_MODEL
read -rs -p '模型服务密钥，可留空 ' QCO_TEXT_KEY && echo
export QCO_TEXT_MODEL QCO_TEXT_KEY
python3 node/qcopc_node.py
```

创建目标时勾选「交给节点上的 AI 撰写文案」。它和「使用已配置模型处理公开商品资料」二选一。节点按渠道接收主机模板和公开资料。模型须在 `choices[0].message.content` 返回含 `title`、`body`、`asset`、`kind` 的非空字符串 JSON 对象，正文须保留完整商品名。主机复验价格、敏感信息等规则。文案模型调用超时为 75 秒。

### 配图机

选择一种出图接口，启动前配置 `QCO_CAPS=illustrate`。用于生成装饰背景的提示词包含商品名。配图会在成品中标为 AI 创意配图，不能作为真实产品外观的证据。

| 变量 | 兼容 Images 接口 | AUTOMATIC1111 接口 |
| --- | --- | --- |
| `QCO_IMAGE_API` | `openai`，默认值 | `a1111` |
| `QCO_IMAGE_URL` | 服务完整图片生成地址，一般以 `/v1/images/generations` 结束 | 例如 `http://127.0.0.1:7860/sdapi/v1/txt2img` |
| `QCO_IMAGE_MODEL` | 必填，使用服务支持的模型 | 使用服务当前已加载的模型，可省略 |
| `QCO_IMAGE_KEY` | 按工具要求设置独立 Bearer 密钥 | 同左 |
| 响应 | `data[0].b64_json` | `images[0]` |

图片接口必须直接返回 Base64 编码的 PNG，节点不会下载返回的图片链接。Images 请求使用 1024 × 1024，AUTOMATIC1111 请求使用 640 × 832。模型服务须支持相应参数。配图调用超时为 110 秒。

### 海报和短片机

按本机示例安装 Playwright 和 Chromium。若需短片，安装可从命令行调用且支持 libx264 的 FFmpeg，设置 `QCO_CAPS=poster,video`。只做海报时填 `poster`，无需 FFmpeg。建议安装 Noto Sans CJK SC、微软雅黑或苹方字体。

- 排版机用离线 Chromium 绘制 720 × 1280 海报或竖屏短片。短片为 6 秒、24 帧每秒、无声 H.264 MP4。它使用固定排版和商品资料，无法控制电脑中任意剪辑软件。
- 「商品图或排版」允许上传 PNG、JPEG 或 WebP，原文件不超过 12 MiB。浏览器会缩放至最长边不超过 1200 像素并转成 PNG。缺图时使用内置图形。选择「AI 背景」需要额外的 `illustrate` 节点，不能同时上传实拍。
- 主机接受最多 2 MiB 的静态 PNG，宽高各 64 至 4096 像素，总像素不超过 900 万。视频最多 8 MiB。主机做格式及完整性检查，无法判断图片含义、商品真实性、授权或视频是否满足每个平台要求。

## 接手异常

| 看到的状态 | 处理方法 |
| --- | --- |
| 无「多机协作」 | 检查主机的 `QCO_NODES`、负责人令牌和节点专用令牌，重启主机，确认当前登录的是同一服务 |
| 离线或等候节点 | 检查节点进程、HTTPS 证书、端口、令牌、`QCO_CAPS` 和依赖。主机仅给最近 8 秒内轮询的空闲节点分配任务。界面在线状态为最近 18 秒内轮询或仍在执行 |
| 等候过久 | 任务可执行后，连续 30 秒没有匹配的在线节点会显示提醒。持续 180 秒后，文案切回主机模板，素材停止制作。恢复设备后点素材任务「重试」。匹配设备仍在线但正忙、正在等上游配图或已暂停派工时，不累计这段时间 |
| 暂时停派 | 节点连续失败两次后停派 60 秒。检查本机工具服务、模型名和输出大小。排障后可点「启用」清除停派状态 |
| 节点中断 | 单次执行权为 180 秒。超时、主机中断后重启或验收失败时，系统可将任务交给其他匹配节点，拒收原执行权下的迟到结果 |
| 已回退或待处理 | 一项任务最多自动尝试 3 次。失败后文案转主机模板，素材停止制作。修好工具后点素材任务「重试」，这会重新计次，可能再次产生费用 |
| 无法下载或发送成品 | 检查主机数据目录、磁盘和代理请求体限制。缺失、损坏或校验不一致的成品不会随发布请求发出。先核对原文件与平台回执，避免反复创建已授权目标 |

可在每个节点的注册对象中加入 `"daily_limit":50`。每个 UTC 自然日最多派工 50 次，主机在授予执行权时落账，失败、停用、重启都不会退还次数。省略该字段时不限制次数。额度用尽后会优先找其他设备，全部缺席或用尽时按上面的 180 秒规则处理。此上限控制派工次数，不能约束每次调用的 token、金额或主机直连模型的用量，仍应在计费平台设置限额。连续失败 5 次会自动停用，排查后可手动启用。

主机根据工具能力、近期在线状态、忙闲和历史验收情况选择设备。可靠性相同时优先分给当天派工较少的空闲设备，避免先上线的节点持续占用任务。**停用节点**会撤销该节点当前执行权并重新排队。**暂停目标或全局派工**会阻止后续派工，已发给工具的请求仍可能完成或产生费用。节点程序加 `--once` 时仅轮询一次，可能领取并实际执行一项任务。

## 资料和发布边界

- 仅接入可信设备。节点能收到商品名、卖点、受众、售价、渠道、适用的文案初稿或制作所需图片。成本、经营预算、库存和订单明细不属于节点任务字段。请勿把凭证或客户资料填入商品介绍或上传图片。
- 文本与图片服务密钥只配置在使用它的设备上。节点使用 HTTPS 访问跨机服务，HTTP 仅限回环地址。地址不能带用户信息、查询参数或片段。不要把负责人令牌、发布令牌或其他设备的节点密钥交给节点。
- 成品和上传素材保存在主机 `QCO_DATA_DIR/assets`，默认 `data/assets`。备份时停止主服务并保存整个数据目录，限制访问权限。停用设备不会删除已保存的素材。
- 默认只交付草稿与成品。带素材自动实发目前仅适用于已授权且有对应发布桥的 Telegram 和 Mastodon。**授权实发后不会逐张等待审图**。如需人工确认，创建目标时保持自动发布关闭。参阅 [社交渠道桥](social.md)。
- 节点运行预设工具。不能远程操作任意程序，也不会替你登录电商账号。外部模型的额度和费用由相应服务商控制。

## 在源码目录验证

下列测试使用临时数据和本机模拟模型、发布接口。界面检查需 Playwright 和 Chromium，短片回归还需 FFmpeg 和 ffprobe。可设置 `QCO_TEST_IMAGES` 保存测试截图。

```bash
cargo build --locked --bin qcopc
python3 tests/fleet.py
python3 tests/fleet_browser.py
QCO_TEST_MEDIA=1 python3 tests/fleet.py
```

### 复现同机并发测试

在源码目录执行 `cargo build --release --locked --bin qcopc`，再运行 `python3 -B tests/dispatch_load.py`。测试在独立临时目录运行 12 个文案节点进程，每个限派 20 次。并发提交 24 个目标，重放其中 6 个请求，验证 144 个渠道任务没有重复调用，48 项库存与报价任务都完成，所有节点都接到任务。用本地模拟接口隔离网络和模型费用。输出的时间只适用于当前测试机。
