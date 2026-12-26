# QCOPC API
同源 /api 路径，Bearer token 仅在服务端设置 QCO_TOKEN 时需要，否则仅本机免登录。POST 必须 JSON。错误是非 2xx {"error":"中文说明"}。成功 POST 返回完整 GET /api/state 形状。时间用 Unix 秒，价格整数分，margin_pct 整数百分数。GET /api/state 每 2 秒左右。以下为结构示例，初始为空。ID 都是字符串，最新目标、事件排在前，任务按生成顺序。web/ 静态文件任意命名，CSP 支持本地资源、inline style 及 data:image，不支持内联脚本。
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
- POST /api/goals 传上面 goal 去掉 id,created_at,paused,order。title和product必填，selling_points/audience选填字符串，price_cents >0，cost_cents>=0, price/cost/offer 上限 1亿分，库存/预留/qty 非负整数上限 100万，reserved<=stock。qty=0表示无询价，offer_cents=0使用标价，margin_pct=0..90, budget_cents 非负整数（经营预算记录，不执行广告花费），start_at=0 即现在，interval_min=0..10080，platforms 至少一个。默认 auto_publish=false、use_models=false，开关仅在可用时显示，实发必须所选全部在白名单且确认。use_models 发送商品公开资料到模型。示例一键可用，全本地。可带 request_id 字符串防重。实发必须传当前 /api/state 返回的 publish_target（账号标识与接口指纹），草稿目标省略此字段。
- POST /api/pause 和 /api/goals/{id}/pause 传 {"paused":true}，恢复传 false。已发出的请求无法撤回。
- POST /api/jobs/{id}/draft 仅 blocked 或 ready 的内容任务能发，传 Draft 四字段，触发再次质检；auto_publish 目标将按排期发出。unknown 不提供重发。
- POST /api/goals/{id}/order 传 {"action":"confirm"} 创建本地订单，仅 qty>0 库存足且 quote 已完成，单价 max(毛利底价,客户出价或售价)，确认客户接受后操作，订单仅本地。之后传 {"action":"ship"} 标已发货，{"action":"collect","amount_cents":1234} 记录本次收款，附带唯一 request_id 为必填项。goal.order 为 null 或 {unit_cents,total_cents,paid_cents,shipped:bool}。不对接银行、物流。
- POST /api/goals/{id}/stock，传 {"stock":900,"reserved":200}。无订单时允许更正库存，自动复核报价、库存和未发出的排期。已确认订单后不可修改该快照。
- 实际发布或登记回款时 `request_id` 必填。重试应沿用原值，禁止不同业务操作复用同一标识。
- 默认内网模式只监听本机，参见 [工作节点](docs/worker.md) 与 [发布桥](docs/connectors.md)。

## 通用委派

- `GET /api/state` 的 `assignments` 按新建时间倒序排列，每项包含 `id,request_id,kind,title,brief,stage,paused,attempts,detail,updated_at,model,plan,result,feedback`。其中 `model` 表示最近一次成功调用的模型标签，`attempts` 表示累计派发的阶段数。切换模型可能使实际 API 调用次数更高。
- `POST /api/assignments` 代表允许将这项任务的资料和中间稿发给已配置的模型。示例请求为 `{"kind":"文档","title":"出库清单","brief":"说明拣货、核对和出现数量差异时的处理方法。","request_id":"example-01"}`。类别为开发、调研、文档或运营。标题限制 1 至 80 字，任务要求限制 1 至 8000 字。同一请求标识和相同参数可安全重试。
- `POST /api/assignments/{id}/pause` 接受 `{"paused":true}` 或 `{"paused":false}`，全局暂停同样有效。已发出的调用可能完成。仅在 `blocked` 时可向 `POST /api/assignments/{id}/retry` 发送 `{}`。该操作重新授权当前模型配置，并从中断步骤继续。
- 正常阶段为 `planning → writing → reviewing → done`。第一次未通过时自动进入 `revising → reviewing`。仍未通过、所有模型不可用、模型配置改变或连续中断时转 `blocked`。文字结果保留在 `result`，未完成的结果仍是草稿。主机重启后会从持久化步骤接续，在途调用可能再次计费。
- 工作节点 API 唯独使用独立的节点令牌，返回精简的任务或确认结果，详见[工作节点](docs/worker.md)。
