# QCOPC API
同源 `/api` 路径，老板接口通过 `Authorization: Bearer <QCO_TOKEN>` 认证。仅独占回环地址且未设置令牌时允许本机免登录。节点、收件箱许可和订单导入使用各自令牌。POST 使用 JSON。客户端应先检查 HTTP 状态码，错误响应可带 `error` 字段。多数老板操作成功后返回 `GET /api/state` 的完整快照，专用接口另有返回值。时间用 Unix 秒，价格整数分，margin_pct 整数百分数。GET /api/state 每 2 秒左右。以下为结构示例，初始为空。ID 都是字符串，最新目标、事件排在前，任务按生成顺序。web/ 静态文件任意命名，CSP 支持本地资源、inline style 及 data:image，不支持内联脚本。
```json
{
 "paused":false,"platforms":["小红书","抖音"],"models":[],"publishable":[],"workers":[],
 "goals":[{"id":"g","created_at":1770000000,"title":"本周推广 A1","product":"A1","selling_points":"雾银、岩黑","audience":"通勤","price_cents":69900,"cost_cents":42000,"stock":860,"reserved":200,"qty":500,"offer_cents":52000,"margin_pct":25,"budget_cents":300000,"platforms":["小红书"],"start_at":1770000000,"interval_min":60,"auto_publish":false,"use_models":false,"paused":false,"order":null}],
 "jobs":[{"id":"j","goal_id":"g","kind":"content","platform":"小红书","status":"ready","attempts":1,"worker":"本机","model":"本地模板","detail":"已验收，未发布","draft":{"title":"标题","kind":"图文","body":"正文","asset":"素材要求"},"due_at":1770000000,"receipt":"","updated_at":1770000000}],
 "events":[{"at":1770000000,"goal_id":"g","message":"已生成方案","level":"ok"}]
}
```
- models 是配置的模型标签字符串数组。publishable 是已接入发布桥且开启白名单的平台名数组。workers 项为 {name,online,last_seen,capabilities:["content"]}，不含本机，本机恒在线。
- job.kind 为 inventory,quote,content。inventory 与 quote 不带平台，非 content draft 为 null，detail 会带计算结果。status 枚举 queued/running/review/scheduled/publishing/ready/done/published/blocked/unknown。ready 仅内容包已验收，scheduled 等待实发，published 仅实发成功，done 为本地已完成。blocked 为缺货或内容质检不合格，unknown 为回执未知禁止自动重发。通过 status 统计。events.level 是 info/ok/warn。
- POST /api/goals 传上面 goal 去掉 id,created_at,paused,order。title和product必填，selling_points/audience选填字符串，price_cents >0，cost_cents>=0, price/cost/offer 上限 1亿分，库存/预留/qty 非负整数上限 100万，reserved<=stock。qty=0表示无询价，offer_cents=0使用标价，margin_pct=0..90, budget_cents 非负整数（经营预算记录，不执行广告花费），start_at=0 即现在，interval_min=0..10080，platforms 至少一个。默认 auto_publish=false、use_models=false，开关仅在可用时显示，实发必须逐渠道符合白名单且获得本次授权。use_models 发送商品公开资料到模型。示例一键可用，全本地。可带 request_id 字符串防重。实发必须传当前 /api/state 返回的 publish_target（账号标识与接口指纹），草稿目标省略此字段。
- POST /api/pause 和 /api/goals/{id}/pause 传 {"paused":true}，恢复传 false。已发出的请求无法撤回。
- POST /api/jobs/{id}/draft 仅 blocked 或 ready 的内容任务能发，传 Draft 四字段，触发再次质检；仅本次目标明确授权的渠道会按排期发出。unknown 不提供重发。
- POST /api/goals/{id}/order 传 {"action":"confirm"} 创建本地订单，仅 qty>0 库存足且 quote 已完成，单价 max(毛利底价,客户出价或售价)，确认客户接受后操作，订单仅本地。之后传 {"action":"ship"} 标已发货，{"action":"collect","amount_cents":1234} 记录本次收款，附带唯一 request_id 为必填项。goal.order 为 null 或 {unit_cents,total_cents,paid_cents,shipped:bool}。不对接银行、物流。
- POST /api/goals/{id}/stock，传 {"stock":900,"reserved":200}。无订单时允许更正库存，自动复核报价、库存和未发出的排期。已确认订单后不可修改该快照。
- 实际发布或登记回款时 `request_id` 必填。重试应沿用原值，禁止不同业务操作复用同一标识。
- 默认内网模式只监听本机，参见 [工作节点](docs/worker.md) 与 [发布桥](docs/connectors.md)。

## 一个目标按渠道交付

`POST /api/goals` 的 `platforms` 列出全部需要制作文案的渠道，`publish_platforms` 只列本次获准实发的渠道。以下为相关字段示例，账号绑定应使用当前工作台返回的完整值。

```json
{
  "platforms": ["小红书", "Telegram", "X", "Mastodon"],
  "auto_publish": true,
  "publish_platforms": ["Telegram", "Mastodon"],
  "publish_target": "<GET /api/state 返回的 publish_target>",
  "interval_min": 30,
  "request_id": "<本次目标唯一标识>"
}
```

- 示例中 Telegram 占首个排期，Mastodon 晚 30 分钟。小红书与 X 的 `due_at` 为 0，验收后为 `ready`，仅交付草稿。改稿、刷新库存和重启都不会增加授权。
- `auto_publish=true` 时，名单须非空、无重复，按 `platforms` 的顺序选取，所有实发渠道必须在白名单中。带素材实发仅限 Telegram、Mastodon。显式 `null`、空数组或改变原请求名单后复用相同 ID 均会被拒绝。
- 旧客户端和旧账本省略名单时沿用全部所选平台实发的规则，任何一个渠道没有获准则拒绝创建。新客户端应明确提交名单。`auto_publish=false` 时必须省略名单，保留所有平台的建议排期。

### 实发截止时间

- 创建自动发布目标时可带 `publish_until`，值为 Unix 时间戳整数秒，最大 4102444800。它必须严格晚于 `max(start_at, created_at) + (实发渠道数 - 1) × interval_min × 60`。省略表示不设截止时间。草稿目标携带此字段，或传入 `null`、0、已过期的时间都会被拒绝。
- 主机时间达到或超过该值时停止向发布桥提交新请求。主机将到期状态持久化为 `goals[].publish_expired=true`，未置位时省略。已验收的 `scheduled` 内容转为 `ready`。仍在制作的内容继续质检，合格后保留草稿。已提交请求继续核对回执，`unknown` 不会自动重发。截止信息不进入节点、模型或发布桥的请求。
- 同一 `request_id` 可在截止后原样重放。不可借重放取消或延长授权。保存带渠道名单的目标使用 `qcopc.v2` 快照，保存首个带截止时间的目标后使用 `qcopc.v3`。新版兼容旧账本，不支持相应规则的旧主机拒绝加载。升级前先备份，回退须使用配套数据。

## 通用委派

- `GET /api/state` 的 `assignments` 按新建时间倒序排列，每项包含 `id,request_id,kind,title,brief,stage,paused,attempts,detail,updated_at,model,plan,result,feedback`。其中 `model` 表示最近一次成功调用的模型标签，`attempts` 表示累计派发的阶段数。切换模型可能使实际 API 调用次数更高。
- `POST /api/assignments` 代表允许将这项任务的资料和中间稿发给已配置的模型。示例请求为 `{"kind":"文档","title":"出库清单","brief":"说明拣货、核对和出现数量差异时的处理方法。","request_id":"example-01"}`。类别为开发、调研、文档或运营。标题限制 1 至 80 字，任务要求限制 1 至 8000 字。同一请求标识和相同参数可安全重试。
- `POST /api/assignments/{id}/pause` 接受 `{"paused":true}` 或 `{"paused":false}`，全局暂停同样有效。已发出的调用可能完成。仅在 `blocked` 时可向 `POST /api/assignments/{id}/retry` 发送 `{}`。该操作重新授权当前模型配置，并从中断步骤继续。
- 正常阶段为 `planning → writing → reviewing → done`。第一次未通过时自动进入 `revising → reviewing`。仍未通过、所有模型不可用、模型配置改变或连续中断时转 `blocked`。文字结果保留在 `result`，未完成的结果仍是草稿。主机重启后会从持久化步骤接续，在途调用可能再次计费。
- 轻量模板工作节点 API 使用独立的节点令牌，返回精简的任务或确认结果，详见[工作节点](docs/worker.md)。

## v0.2 扩展

| 请求 | 约定 |
| --- | --- |
| `GET /api/state` | 新增 `fleet.nodes` 和 `fleet.tasks`、`erp`、`inbox`、`publish_scopes`。节点令牌、任务执行权、消息原文和素材文件不在其中 |
| `POST /api/emergency-pause` | 老板发送 `{}` 仅暂停主机派工，返回 `{"paused":true}`。企业网关允许有效身份在订阅失效时急停，不返回快照 |
| `POST /api/fleet/upload` | 老板提交 `{"data_base64":"…"}`，PNG 最大 2 MiB，返回 `{"id":"…"}` 用于商品原图 |
| `POST /api/goals` | 可选 `campaign_brief` 为最多 200 字的公开宣发重点，交给节点文案或主机文案模型。可传 `node_copy` 布尔值，与 `use_models` 互斥。可选 `creative` 为 `poster`、`video`、`ai_poster`、`ai_video` 或空字符串。非 AI 背景可配 `source_id`。使用节点必须带唯一 `request_id` |
| `POST /api/fleet/invite` | 直接登录主机的老板发送 `{"name":"studio-2","capabilities":["copy","poster"],"daily_limit":30}`。每日派工次数可省略。返回 `{code,expires}`，到期时间为 Unix 秒。同名重发作废未用旧码 |
| `POST /api/node/join` | 用接入码作 Bearer，发送 `{}`，仅成功一次。返回 `{name,token,capabilities}`。此后节点只使用自己的 token |
| `POST /api/fleet/revoke/{name}` | 老板发送 `{}`，移除动态配对并收回该设备的在途任务。返回新状态。静态节点仍需从配置移除 |
| `POST /api/node/claim` | 用设备令牌发送 `{"capabilities":["copy"],"heartbeat":true,"tools":{"copy":"Ollama · qwen3:4b"},"standby_models":["LM Studio · demo"]}`。返回 `{"task":null}` 或任务。主机取授权范围、当前在线能力与本次申请的交集 |
| `POST /api/node/heartbeat` | 同一节点提交 `{id,lease}`，返回 `{ok:true,expires}`。新版节点每 5 秒续期，断联满 22 秒或总执行时长达 180 秒后不能再续期或提交。未开启心跳的旧版仍使用 180 秒固定期限 |
| `POST /api/node/finish` | 同一节点提交 `id`、`lease`，另附 `draft`、`data_base64` 或 `failed:true`。返回 `{"ok":true,"accepted":true}` 表示收件并通过节点交付检查。若 `accepted:false`，由主机重新分派或回退。收到明确回执后结束本次交付。最终发布状态另查快照 |
| `POST /api/fleet/nodes/{name}` | 老板发送 `{"enabled":false}` 撤销该设备当前执行权并停用整机，传 true 启用整机。发送 `{"enabled":true,"capability":"copy"}` 仅恢复该设备的文案工具 |
| `POST /api/fleet/retry/{id}` | 老板发送 `{}` 重新制作受阻素材，原有实发授权仍有效 |
| `GET /api/fleet/assets/{id}` | 老板按制作任务 ID 读取已校验的成品，返回 PNG 或 MP4 文件 |
| `GET /api/inbox`、`GET /api/inbox/page/{n}` | 老板查看消息，页号从 0 起。同步用 `POST /api/inbox/sync` 发送 `{}`，回复用 `POST /api/inbox/{id}/reply` 发送 `{"text":"…"}` |
| `GET /api/inbox/permit` | 本机社交桥使用独立收件箱令牌查询主机自动回复许可，返回 `{"enabled":true}` 或 `{"enabled":false}`。企业前端网关不转发此端点 |

**节点交付回执。** 主机为启用心跳的制作任务返回 `task.retry_delivery:true`。仅该标志为真且传输中断或遇到临时错误时，节点可在同一次派工下原样补传 `POST /api/node/finish`。主机暂时无法保存有效素材或写入账本时返回 HTTP 503，不记为工具验收失败。未收到回执时仍应维持心跳。没有此标志的任务不补传。

主机在同一笔 SQLite 事务中保存验收结果和回执。每台设备只保留最近一次的结果摘要和验收结论。回执自保存起最多 180 秒有效，设备领取下一项任务、原任务重新派发、停用整机或解除配对都会提前使回执失效。只有原设备凭证、原任务及原执行权下的相同内容可以取回同一结论，修改过的内容不能覆盖结果。回执不是新的执行权，也不触发发布。回执不进入老板快照。

接入码有效 600 秒，主机重启后失效。仅允许在可信 HTTPS 根地址或本机回环 HTTP 下将 `根地址#接入码` 粘贴给节点程序。接入码与设备凭证不得放在 URL 查询、日志或业务字段中。企业网关不转发邀请、解除配对和节点 API。

`fleet.pairing` 表示当前入口能否配对。节点的 `paired` 区分动态配对和静态注册。`tools` 仅报告本次申请的工具名称，`standby_models` 是最多五个备用文案模型名称，单个名称不超过 80 个字符。两字段均可省略，重启后等待节点再次上报。`capabilities:[]` 表示在线但暂时无可用工具。任务状态中的 `expires` 为当前有效期限，过期心跳和结果不会恢复原执行权。

`fleet.nodes[].score` 保留节点累计验收数、失败数及整机停用标志 `disabled`。设备的所有工具共用 `today` 和 `daily_limit`。使用 `score.tools[能力名]` 查看单项 `accepted`、`failed`、`streak`、`last_success`、`cooldown`、`cooling` 和 `disabled`。以主机计算的 `cooling` 判断是否仍在冷却，`cooldown` 为截止时间戳。旧版的整机连败和冷却字段仅供兼容。

单项恢复只接受已注册的能力名和 `enabled:true`。整机停用时须先启用设备。恢复会清除该项冷却、自动停用和当前连败次数，保留累计记录和当日用量。重复恢复正常工具不改变计数，恢复操作不会重开已经回退或受阻的任务。

发布前展示 `publish_scopes` 并原样回传当前 `publish_target`，账号、接口和授权范围参与绑定。参见[发布桥](docs/connectors.md)、[多机调度](docs/fleet.md)、[收件箱](docs/social.md)、[ERP 接口](docs/erp.md)和[订阅网关](docs/hub.md)。
