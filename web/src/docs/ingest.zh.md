# 数据接入接口

OntoNexus 通过**来源（source）**拉取或接收文档。有两种面向系统集成的来源使用 JSON 通信：**自定义来源（Custom）**由 OntoNexus 定时轮询你的服务，**API 来源**由你的服务主动推送给 OntoNexus。两者共享同一套身份语义：每条内容都有一个稳定 ID，重复推送或返回同一个 ID 会**原地更新同一篇文档**——旧内容保留为历史版本、搜索重新索引、知识图谱重新抽取。

## 如何选择接入方式

| | 自定义来源（拉取） | API 来源（推送） | Statements 来源（推送） |
|---|---|---|---|
| 谁发起 | OntoNexus 按计划发起 | 你的服务随时发起 | 你的服务随时发起 |
| 认证 | 你在来源里配置的可选请求头 | 每个来源独立的 Bearer 令牌 | 每个来源独立的 Bearer 令牌 |
| 发送内容 | 带正文的条目 | 带正文的文档 | 已经符合抽取契约的陈述；不调用模型读取 |
| 适合场景 | 订阅源、导出数据、周期快照 | 事件驱动系统、脚本、CI | 传感器、事件总线，以及已经知道 `{事物, 关系, 值, 时间}` 的系统 |
| 删除信号 | 响应里的 `deleted` 数组 | 推送中的 `deleted: true` | 推送中的 `deleted: true` |

---

## RSS 来源

RSS 来源沿用原有的 `rss` 来源类型，可以工作在两种模式：

- **仅订阅源内容**（`content_mode: "feed"`）：保持兼容。OntoNexus 只保存订阅源正文或摘要，不会请求链接指向的文章。
- **新条目抓取全文**（`content_mode: "full_new_items"`）：需要显式开启。首次成功同步会把当前订阅源记为基线，不导入任何文档；之后发现的新条目会被持久记录，并在后台补抓全文。

补抓全文优先使用订阅源自带的完整 HTML（`content:encoded`），并将其转换为安全的 Markdown。如果内容缺失或过于单薄，OntoNexus 会通过受限制的 SSRF 防护客户端抓取第一个备选 HTTP(S) 文章链接，执行可读性正文提取，再转换为 Markdown。抓取链接失败或只有摘要的条目会保持可重试或终止状态，并附带结构化诊断信息；**不会**被标记成已完成全文抓取。来源状态栏会显示待处理、排队、重试、完成和终止等计数；逐条排障数据保留在内部。

只有在开启之后新观察到的条目才会进入全文补抓。从 feed 模式切换到 full 模式，或在 full 模式开启期间修改订阅源 URL，都会开始一个新的基线轮次；切换回 feed 模式会停止新的补抓任务，但保留已有的账本历史。浏览器渲染、需要登录的页面、Cookie、绕过付费墙、验证码挑战、递归链接、静态资源和语音转写都不在这个功能范围内。

---

## 自定义来源——拉取接口

创建一个**自定义来源**，指向你控制的任意 URL。每次同步（手动、定时或 cron）时，OntoNexus 都会发送：

```
GET {endpoint}?since=2026-08-26T19:43:24Z
Authorization: <你配置的请求头，如果有>
```

- `since` 是上次成功同步的时间（RFC 3339）。**首次同步不会带这个参数**——这时请返回全部内容；之后可以只返回自该时间点以来有变化的内容。重复返回未变化的条目没有问题：系统会按内容哈希跳过它们。
- 如果你在来源上配置了*授权请求头*，它会原样放在 `Authorization` 请求头里发送。它保存在服务端，之后不会在任何 API 响应中再次显示。

返回下面的 JSON：

```json
{
  "items": [
    {
      "id": "note-42",
      "title": "部署手册",
      "content": "# 手册\n每次发布前重启摄入 worker。",
      "doc_time": "2026-08-20T09:00:00Z",
      "mime": "text/markdown"
    }
  ],
  "deleted": ["note-17"]
}
```

字段说明：

| 字段 | 必填 | 含义 |
|---|---|---|
| `id` | 是 | 在这个来源内稳定的唯一标识。相同 `id` + 新 `content` 会原地更新文档。 |
| `title` | 否 | 显示名称；缺少扩展名时根据 `mime` 推断。默认使用 `id`。 |
| `content` | 是 | 条目的完整文本（不是增量 diff）。 |
| `doc_time` | 否 | RFC 3339 时间。会成为文档在时间轴上的位置——有真实发布时间/生效时间时请尽量填写。 |
| `mime` | 否 | `text/markdown`（默认）、`text/plain` 或 `text/html`。 |
| `deleted` | 否 | 你的来源已经下线的 `id` 数组。匹配的文档会标记为“不在来源中”，**不会**自动删除——需要人在文档库中确认。再次返回该条目会清除标记。 |

说明：

- 响应中没有出现的条目**不会**被当成已删除（响应可以是增量结果）。只有 `deleted` 数组表示下线。
- `localhost` 上的端点会直接请求，不经过系统 HTTP 代理。

---

## API 来源——推送接口

创建一个 **API 来源**，它会获得自己的推送令牌（可以在来源的“令牌”对话框中查看或轮换）。然后：

```
POST {your-ontonexus-base}/api/v1/sources/{source_id}/ingest
Authorization: Bearer utp_…
Content-Type: application/json
```

```json
{
  "filename": "runbook.md",
  "content": "# 手册\n每次发布前重启摄入 worker。",
  "doc_time": "2026-08-20T09:00:00Z",
  "external_id": "note-42"
}
```

| 字段 | 必填 | 含义 |
|---|---|---|
| `filename` | 是* | 显示名称；当 `external_id` 缺失时也作为兜底身份标识。*带 `external_id` 的墓碑消息中可以省略。 |
| `content` | 是* | 完整文本。*`deleted` 为 `true` 时可以省略。 |
| `doc_time` | 否 | RFC 3339 时间；文档在时间轴上的位置。 |
| `external_id` | 否 | 稳定身份标识。同一标识 + 新内容会原地更新。不提供时使用 `filename` 作为身份。 |
| `deleted` | 否 | `true` 表示把对应文档标记为“不在来源中”（墓碑）。之后用同一身份正常推送会恢复它。 |

响应会告诉你执行结果：

```json
{ "action": "created" }
```

`created`（新建）· `updated`（更新）· `moved`（内容相同但改了名称）· `unchanged`（未变化）· `marked_missing`（标记为缺失）· `duplicate`（知识库中已经以另一篇文档保存了完全相同的内容，`duplicate_of` 会指向它；该文档可能在回收站中；这次没有创建或修改任何内容）。

使用 `external_id` 时，ID 就是身份：相同内容换一个新 ID 不会接管正在使用的旧 ID 文档。要给某个 ID 改名，请先把旧 ID 墓碑化（`"deleted": true`），再用新 ID 推送相同内容；新 ID 会接管这篇文档及其历史，并返回 `moved`。

curl 示例：

```bash
curl -X POST "https://ontonexus.example.com/api/v1/sources/01a0…/ingest" \
  -H "Authorization: Bearer utp_…" \
  -H "Content-Type: application/json" \
  -d '{"filename":"runbook.md","content":"# 手册 v2 …","external_id":"note-42"}'
```

---

## Statements 来源——结构化推送接口

创建一个 **Statements 来源**，它会像 API 来源一样获得自己的推送令牌。如果你的系统已经持有结构化陈述，不想先把它写成自然语言再让模型读回来，就可以使用这个接口。这里**完全不调用模型**：请求体会作为文档保存，并由读取抽取器回复的同一个解析器读取，因此推送的陈述在每个方面都和文档产生的开放陈述一样。它仍然通过对齐进入类型化图谱，不会提前成为标准事实。

```
POST {your-ontonexus-base}/api/v1/sources/{source_id}/statements
Authorization: Bearer utp_…
Content-Type: application/json
```

```json
{
  "external_id": "obs-000412",
  "doc_time": "2026-09-23T08:14:03Z",
  "e": [["cup-7", "cup", true], ["kitchen table", "table", true]],
  "s": [[null, "cup-7", "is on", "kitchen table", null, {}, "08:14:03", null]],
  "n": []
}
```

| 字段 | 必填 | 含义 |
|---|---|---|
| `external_id` | 是 | 稳定身份标识。同一标识 + 新内容会原地更新，并记录一个版本。一个观测对应一个身份：相同载荷换一个新身份就是第二次观测，有它自己的 `doc_time`，不是改名。 |
| `doc_time` | 否 | RFC 3339 时间；这次观测自身的时间。不提供时条目没有日期。 |
| `e` | 是 | 事物列表：`[名称, 类型词, 是否专名]`。`named` 为 `true` 表示名字，`false` 表示描述。 |
| `s` | 是 | 陈述列表：`[引文, 主语, 短语, 宾语, 值, 限定信息, when, ended]`。`quote` 必须为 `null`；`subject` 和 `object` 必须是 `e` 中列出的事物；`object` 与 `value` 二选一；`qualifiers` 是以你自己的角色词为键的对象；`when` / `ended` 是你平时书写的时间词。 |
| `n` | 是 | 其他名称列表：`[实体名, 另一个名称, 引文]`，引文必须为 `null`。可以为空。 |
| `deleted` | 否 | `true` 表示把对应条目标记为“不在来源中”。 |

出现任何其他字段都会返回 `422`，因此写错的 `predicate` 或 `class` 不会被当成类型化事实放过：这份契约没有为它们预留位置。`subject` 或 `n` 行里的实体如果没有出现在 `e` 中，也会同样被拒绝，而不是稍后悄悄丢掉。请求体超过 64 KiB 或陈述超过 200 条也会被拒绝。

如果你的系统推送的每个名称本来就是唯一的（例如 `owner/repo:src/a.ts#parseDate`），可以在来源配置里设置 `{"names": "identity"}`。来自该来源的名称会直接挂到同名实体上（大小写不敏感，在同一类中或无类限制），不存在时创建新实体，不看上下文文本。它不会生成名称向量，因此不会排队产生近似名称对。只在另一个类下存在的名称会在当前来源的类下创建，并且仍会排队进行类型漂移审核，除非这两个类已声明互斥。

接入系统前需要知道两件事：

- **发送事件，不要发送状态。** 如果一行记录代表系统当前状态，应该挂载成数据库在查询时读取，而不是推送到这里。把状态复制进账本，两份状态会逐渐不一致。
- **同一身份的新推送不会关闭旧陈述。** 较早的那条会过期并进入审核；结束一个时间区间是类型化层的事情，由对齐和时态引擎完成，不是由推送接口决定。

响应格式与 API 推送相同：`{ "action": "created" }` · `updated` · `unchanged` · `marked_missing` · `duplicate`（带 `duplicate_of`）。它永远不会返回 `moved`：保存的文档自身带着 `external_id`，所以两个身份不会共享同一篇内容。

---

## 读回已推送的文档

API 或 Statements 来源推送的文档，可以通过推送时使用的身份读回：`external_id`；如果 API 推送没有提供 `external_id`，则使用 `filename`。身份标识放在查询字符串里并进行 URL 编码，因此可以包含 `/`。

```
GET {your-ontonexus-base}/api/v1/kbs/{kb_id}/sources/{source_id}/documents/by-external-id?external_id=note-42
Authorization: Bearer utp_pat_…
```

凭据必须是可以查看该知识库的用户的个人访问令牌（或已登录会话）；只授权给其他知识库的令牌会得到 `404`。这里**不接受**来源推送令牌，因此即使推送令牌泄露，也只能用来推送。

```json
{
  "id": "0199…",
  "external_id": "note-42",
  "filename": "runbook.md",
  "mime": "text/plain",
  "sha256": "9f2c…",
  "size_bytes": 57,
  "status": "ready",
  "doc_time": "2026-08-20T09:00:00Z",
  "updated_at": "2026-08-20T09:00:04Z",
  "version": 2,
  "content": "# 手册 v2 …",
  "versions": [
    { "version": 1, "sha256": "41aa…", "size_bytes": 54, "ingested_at": "2026-08-19T10:00:00Z" },
    { "version": 2, "sha256": "9f2c…", "size_bytes": 57, "ingested_at": "2026-08-20T09:00:04Z" }
  ]
}
```

`content` 是当前版本的文本；旧版本可以通过 `GET /api/v1/documents/{id}/content?version=N` 读取。被标记为“不在来源中”的身份、回收站中或已清除的文档，以及从未由这个来源推送过的身份，都返回 `404`。

## 搜索已推送内容

服务可以使用同一个个人访问令牌检索知识库里的分块。这里同样不接受推送令牌。

```
POST {your-ontonexus-base}/api/v1/kbs/{kb_id}/search
Authorization: Bearer utp_pat_…
Content-Type: application/json

{ "q": "harvest report", "top_k": 20, "offset": 0 }
```

`q` 必填。`top_k` 默认 10，最大 50；`offset` 默认 0。`as_of`（RFC 3339 时间点）可以读取知识库在当时的样子；排名是在 `as_of` 过滤命中之前计算的。出现任何其他字段都会返回 `422`。

要限定搜索某一个来源，可以加 `source_id`；属于其他知识库的来源会得到 `404`。要缩小到某部分推送内容，也可以加 `external_id_prefix`，例如 `"docs/"`：只搜索 `external_id` 以它开头的文档，前缀里的 `_` 和 `%` 按普通字符处理。使用前缀时必须有 API 或 Statements 来源的 `source_id`，否则返回 `422`（`prefix_needs_push_source`）。要查一个精确的 `external_id`，按上面的方式读回文档即可。这两个过滤条件都会在每个检索通道内先应用再融合，因此分页行为与不使用时一致。

```json
{
  "results": [
    {
      "id": "0199…", "document_id": "0199…", "seq": 3, "text": "…", "filename": "obs-000412.json",
      "source_id": "0199…", "external_id": "obs-000412",
      "score": 0.0328, "bm25_rank": 1, "vector_rank": 2
    }
  ],
  "offset": 0, "top_k": 20, "has_more": true, "vector_used": true
}
```

`external_id` 是推送时使用的身份标识，因此可以把命中结果对应回自己的记录；不是通过 API 或 Statements 推送的文档，该字段为 `null`。`score` 只用于单次查询内排序，不同查询之间不能比较。`bm25_rank` 和 `vector_rank` 从 1 开始，命中没有进入对应通道时为 `null`。没有嵌入模型响应时，`vector_used` 为 `false`，结果就是纯关键词匹配。

当 `has_more` 为 `true` 时，把 `offset` 增加 `top_k` 继续翻页。分页深度上限是 100：`offset + top_k` 大于 100 的请求会返回 `422`（`page_too_deep`），到达 100 的那一页 `has_more` 为 `false`。只有在两次请求之间知识库没有变化时，各页结果才能无重复地拼起来。

---

## 共同语义

- **按身份追踪，不按文件名。** 文档通过 `custom:{id}` / `api:{external_id}` / `statements:{external_id}` 键追踪。改名会被识别为移动；内容变化会更新同一篇文档。
- **更新保留历史。** 每次内容变化都会记录一个版本；以前抽取出来的知识保留自己的证据来源。
- **删除是标记。** 墓碑会设置“不在来源中”标记；文档库会显示清理操作，由人确认后才真正删除。
- **`doc_time` 决定时间轴。** 没有提供 `doc_time` 的文档会回落到摄入时间——真实时间戳能让时态图谱有意义得多。
