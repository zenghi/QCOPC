# 主程序更新与离线替换

`qcopc-updater` 只处理安装目录里的 `qcopc`，Windows 对应 `qcopc.exe`。可定时检查并下载。**安装需要独立执行离线命令并明确授权。** 更新器不会启动下载的程序，不会运行安装脚本，也不修改网关、发布桥、节点、更新器自身或业务数据库。

## 验证实现

```bash
cargo build --locked --bin qcopc-updater
cargo test --locked --bin qcopc-updater
python3 tests/update.py
```

集成测试需要 Python 3 和 OpenSSL 3，在临时目录生成一次性测试签名，使用回环 HTTP 服务和无执行功能的样本文件。测试覆盖篡改、过期、错平台、重定向、版本回退、定时暂存、服务锁、离线替换和备份。不涉及真实安装或外部更新站点。

## 使用方配置

先从可信渠道获取发行方的 Ed25519 更新公钥。公钥为原始 32 字节的 64 位十六进制编码，应与授权签名公钥分开管理。以下 Bash 示例中的域名、安装目录和版本均须替换。正式环境要保证安装目录、公钥配置、版本记录和系统时钟只有可信管理员可修改。

```bash
export QCO_UPDATE_DIR=/opt/qcopc
export QCO_UPDATE_MANIFEST_URL=https://updates.example.com/stable/linux-x86_64/manifest.json
export QCO_UPDATE_PUBLIC_KEY='填写发行方公钥'
export QCO_UPDATE_CURRENT_VERSION=0.2.0
./qcopc-updater check
./qcopc-updater stage
```

| 命令 | 行为 |
|---|---|
| `check` | 获取并验证签名清单，报告可用版本，保留现有程序 |
| `stage` | 下载通过清单验证的版本，校验字节数和 SHA-256，暂存在安装目录 |
| `watch` | 启动时执行一次暂存检查，然后按指定间隔继续。检查失败后仅记录并等待下次 |
| `apply` | 无需联网。必须设置安装授权和服务数据目录，重新验证清单与暂存内容后替换文件 |

启动定时暂存可以使用 `QCO_UPDATE_INTERVAL_SECS=21600 ./qcopc-updater watch`。默认每 6 小时一次，可设为 300 到 86400 秒。按 Ctrl+C 停止。即使环境里存在安装授权，前三个命令也不会替换程序。

### 维护窗口内安装

1. 确认有与新版本匹配的数据备份和迁移方案。停止所有使用该安装目录的主服务实例，暂停更新检查，避免同时写入。更新器只核对显式指定的数据目录里的 `qcopc.lock`，无法代查其他实例。
2. 确认 `QCO_UPDATE_DIR` 和 `QCO_UPDATE_PUBLIC_KEY` 仍有效。将 `QCO_DATA_DIR` 指向已初始化的实际服务数据目录，再针对本次命令授予安装权限。

```bash
QCO_DATA_DIR=/srv/qcopc/alpha QCO_UPDATE_APPLY=1 ./qcopc-updater apply
```

3. 更新器先保留上版文件为 `qcopc.previous` 或 `qcopc.exe.previous`，再在同一目录用重命名完成主文件替换。若系统拒绝替换正在使用的程序，请核对服务状态。检查返回码及实际文件后，按原有服务管理方式手动启动并验证。备份仅保留最近一版，Unix 备份默认无执行权限。
4. 回退属于独立的管理员恢复操作。请核对旧版本与数据库的兼容性，必要时恢复配套数据备份。不要把修改签名清单、删除版本记录或改变系统时钟当成常规回退流程。

### 校验与限制

- 只接受 HTTPS，禁用代理、重定向和客户端自动重试。不接收带凭证、查询参数或片段的清单 URL。仅测试设置 `QCO_UPDATE_TEST_LOOPBACK=1` 时允许数字回环地址上的 HTTP。生产环境请勿设置。
- 更新包最多 256 MiB，签名清单最多 16 KiB。支持稳定版三段数字版本号。更新器比较编译版本、显式当前版本和本机保留的最新签名记录。禁止降低版本或为同一暂存版本改换摘要。若曾手工安装更高版主程序，务必将 `QCO_UPDATE_CURRENT_VERSION` 设置为实际版本。更新器不会运行主程序查询其版本。
- `.qcopc-update.json` 是最近成功暂存的签名记录，即使过期也作为版本下限。`.qcopc-update.bin` 是已验证的暂存包。安装前会重新验证签名、有效期、长度和摘要。更换发行密钥需要管理员同步迁移可信记录。更新器不能防止有本机管理员权限的人改写信任根或删除记录。
- 此工具只处理单个未压缩文件。涉及多组件兼容性、平台公证、数据库变更或服务重启的版本，应另行安排发布和验证。

## 发行方准备清单

文件按系统和架构分开部署，例如 `linux-x86_64`、`windows-x86_64`、`macos-aarch64`。平台标识取 Rust 的 OS 和 ARCH。清单固定为 `manifest.json`。主程序的下载地址固定由同目录、已签名版本号和文件名组成，例如 `https://updates.example.com/stable/linux-x86_64/0.3.0/qcopc`。服务端不能指定另一个下载地址。

下面示例在独立的签名环境运行。假设已把待发布的 Linux 主程序放到 `0.3.0/qcopc`，离线签名密钥由发行方保管。示例生成 UTF-8 JSON 字符串 `payload`，对原始字节做 Ed25519 签名，再将字符串和十六进制签名一起写入外层 JSON。签名后不可重新排版内层字符串。

```bash
python3 - <<'PY'
import hashlib, json, pathlib, time
data = pathlib.Path("0.3.0/qcopc").read_bytes()
fields = dict(schema="qcopc-update-v1", version="0.3.0", platform="linux-x86_64",
              file="qcopc", bytes=len(data), sha256=hashlib.sha256(data).hexdigest(),
              expires_at=int(time.time()) + 7 * 86400)
pathlib.Path("payload.json").write_bytes(json.dumps(fields, separators=(",", ":")).encode())
PY
openssl pkeyutl -sign -rawin -inkey /secure/update-signing.pem -in payload.json -out payload.sig
python3 - <<'PY'
import json, pathlib
doc = {"payload": pathlib.Path("payload.json").read_bytes().decode(),
       "signature": pathlib.Path("payload.sig").read_bytes().hex()}
pathlib.Path("manifest.json").write_bytes(json.dumps(doc).encode())
PY
```

先部署版本目录中的文件，再发布签名清单。不要把签名私钥、环境配置或业务数据放到分发目录。
