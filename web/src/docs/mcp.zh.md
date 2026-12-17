# 通过 MCP 使用智能体

OntoNexus 会把每个知识库作为一个 **Model Context Protocol（模型上下文协议，MCP）服务器**提供出来。任何 MCP 客户端——Claude Desktop、Cursor、智能体框架或脚本——都可以搜索知识库、读取文档、查询实体，以及查看发生了什么变化，并且遵循令牌持有人原本的权限。读取只需要一个令牌。只有一个工具会写入：`remember` 要求由具有编辑权限的人提供的 `write` 令牌，而且它记录的内容在进入图谱之前会**等待人工确认**。

## 获取令牌

令牌属于人，而不是属于知识库：**账户 → 智能体与令牌 → 个人访问令牌**。

| 字段 | 含义 |
|---|---|
| 名称 | 方便你自己记录；会显示在令牌列表和审计日志中 |
| 权限范围 | `read`（默认）或 `write`。范围是**上限**，不是额外授权：令牌永远不能做持有人自己做不到的事情。`remember` 同时需要 `write` 范围和该知识库的编辑权限。只读用户的 `write` 令牌仍然不能写入 |
| 知识库 | 可选。留空时令牌可以访问持有人能打开的所有知识库；选中某些知识库则只限这些库 |
| 有效期 | 默认 90 天 |

令牌值（`utp_pat_…`）只在**签发时显示一次**。吊销会在下一次调用时生效。

智能体用令牌做的任何事情，都会以令牌持有人的身份记录在知识库的活动记录中，并带上工具名称，因此令牌不能绕过审计记录。

## 接入端点

```
POST /api/v1/kbs/{kb_id}/mcp
Authorization: Bearer utp_pat_…
Content-Type: application/json
```

每个知识库有一个端点，使用 JSON-RPC 2.0 协议（MCP 协议版本 `2025-06-18`，无状态 HTTP）。`kb_id` 就是浏览器 URL `/kb/{kb_id}/…` 里的知识库 ID。

支持三个方法：

- `initialize` —— 能力与协议版本
- `tools/list` —— 下面的工具及其 JSON Schema
- `tools/call` —— 调用一个工具

## 工具列表

| 工具 | 回答什么问题 |
|---|---|
| `search_chunks` | 对知识库文档做全文 + 语义检索。返回最匹配的 6 个片段，每个截断到 800 个字符并带有 `document_id`。传入 `as_of` 可以按知识库在那一刻的状态检索——包括更早的版本和后来删除的文档；全文召回始终针对当前索引，因此命中结果方向正确但可能不完整 |
| `get_document` | 按 `document_id` 读取一篇文档，按顺序返回全部段落，每次最多返回 24,000 个正文字符。被截断时，根据提示中的可选 `offset` 再次调用即可继续 |
| `find_entities` | 按（部分）名称查找实体：ID、类型，以及同名实体较多时的区分信息。部分名称结果被截断时会报告匹配总数；用更具体的名称可以缩小范围 |
| `entity_facts` | 查询一个实体的事实及有效期区间，使用 `limit` 和 `offset` 分页。传入 `at`（日期）可以查看那一天世界上的情况；这是回答“2024 年谁是 X”的工具。传入 `as_of`（日期或 RFC3339 时间点）可以查看知识库当时记录的事实——在后来修正、撤回和合并之前，“备忘录到来之前我们记了什么”。两个参数可以组合：`at` 表示问的日期，`as_of` 表示当时的记录视角 |
| `neighbors` | 与一个实体直接相连的实体，一跳范围，按谓词分组；可以用 `predicate` 或 `object_type` 缩小范围。参数既可以是名称也可以是 ID |
| `timeline` | 一个实体按世界时间排序的带日期事实；用 `since` / `until` 限定时间窗口 |
| `paths_between` | 连接两个实体的事实链，最多三跳，最短路径优先。带 `at` 时每条边都必须在那个时刻成立；带 `as_of` 时按知识库当时的记录查找路径 |
| `changes` | 在一个**记录时间**窗口内，图谱学到了或修订了什么：新增断言、修正、拒绝、合并。不需要指定实体；适合问题里说的是某个时间段而不是某个主体的情况。每次最多返回 40 个事件，用 `offset` 继续翻页 |
| `list_rules` | 业务规则及其条件和结论，以及声明的本体公理（传递、对称、逆关系和子属性）及它们推导出的属性/关系；如果该知识库关闭了推导，也会说明 |
| `rule_matches` | 某条业务规则当前标记出的实体及其前提。使用 `list_rules` 给出的业务规则 ID |
| `search_docs` | 搜索 OntoNexus 自身手册，回答平台如何使用的问题；绝不会搜索用户文档 |
| `remember` | 向知识库记忆记录一句话。**需要具有编辑权限的 `write` 令牌**；没有权限的令牌在 `tools/list` 中看不到这个工具，强行调用也会说明原因 |

这里两个时间轴很重要。`at` 读取**世界时间**（事情什么时候为真）；`as_of` 读取**记录时间**（OntoNexus 在那一刻记录了什么，在修订之前）；`changes` 列出某段时间内这条轴上发生的变化。它们被刻意分开：如果合并成一个参数，“三月发生了什么”和“我们三月知道了什么”就会混淆，而两者听起来都很合理。

`entity_facts` 返回的推导事实会带上产生它的规则名称。对于本体公理，文本会包含其定义属性，例如 `[rule: inverse of works_at]`。结构化结果里的 `rule_name` 也带有同样的说明。该属性可能和推导事实自身的关系不同，包括那些公理后来已经被撤销的历史事实。

## 外部读取契约

**RDF 导出是受支持的机器可读读取契约。**
`GET /api/v1/kbs/{kb_id}/export?format=turtle|jsonld` 会流式导出整个知识库，包括被撤回和修正的断言、两条时间轴、引用证据、来源文档，以及关联到规则和前提陈述的推导。导出使用 RDF 具体化（reification）、PROV-O 和 schema.org。这个映射就是兼容性边界：破坏性修改需要一条决策记录说明原因。

实体、断言、推导、规则和文档都使用基于 UUID 的 IRI：
`urn:ontonexus:kb:{kb_id}:entity:{id}`、`…:fact:{id}`、`…:derived:{id}`、
`…:rule:{id}` 和 `…:document:{id}`。同一个已存储对象在多次导出之间保持同一身份；重建图谱不是保持身份的操作。使用 `?base=https://example.org/` 时，会生成 `https://example.org/kb/{kb_id}/{kind}/{id}`。合并多个导出时请保持同一个 base。导入的类和关系保留它们原来的 IRI。

本体导出会包含显式保存的 `owl:inverseOf` 和 `rdfs:subPropertyOf` 链接，使用目标属性导入的 IRI 或已有的基于键的 IRI。它会复制知识库内的声明，而不会自动补上互为逆关系的链接，也不会计算传递闭包。

推导通过 `prov:wasGeneratedBy` 指向 `…:rule:{id}`。规则资源类型是 `prov:Activity`，并按类别额外标注为 `urn:ontonexus:ns:AxiomRule` 或 `urn:ontonexus:ns:BusinessRule`；它带有 `rdfs:label`（业务规则的名称，或公理规则的种类）。公理规则还会声明 `urn:ontonexus:ns:axiomKind`（`transitive`、`symmetric`、`inverse` 或 `sub_property`）以及 `urn:ontonexus:ns:declaredOn`（公理声明的谓词；对于 `inverse` 和 `sub_property`，它不同于结论的谓词）。业务规则的判断条件、操作数和表达式不会导出：规则 IRI 标识的是已存储的规则，而不是某个历史版本的规则定义，且业务规则是原地修改的（[#902](https://github.com/CalmBuilder/OntoNexus/issues/902)）。

MCP 仍然是面向智能体的接口。下面的结构化结果使用同样的 UUID，因此集成可以把选中的结果关联到导出的账本。普通的 `/api/v1` UI 响应结构**不是**兼容性承诺：它们没有 OpenAPI 契约，也没有弃用策略。上述导出路由是明确的例外，而不是对该前缀下所有路由的承诺。

导出目前还不包含冲突/审核状态（[#564](https://github.com/CalmBuilder/OntoNexus/issues/564)），也不包含引用背后的分块身份。单实体导出和 SPARQL 端点也尚未实现。MCP 和导出都不承诺历史证明快照：`as_of` 会选择当时存在的推导，但证明使用的是当前的前提链接。来源文档链接是已保存的证据来源，而不是一份单独版本化的证据集合快照。

## 文本之外的结构化结果

`find_entities`、`search_chunks`、`entity_facts` 和 `changes` 会在原本的人类可读 `content` 之外，同时在 `result.structuredContent` 返回一个 JSON 对象。不需要额外参数或协议升级。其他工具仍然只返回文本。请直接读取 JSON 字段；文本只是展示，不是用来解析的格式。

每个结构化结果都包含 `kb_id`。ID 是不透明 UUID 字符串，时间是保留小数秒的 RFC3339，未知可选值为 `null`，空集合为 `[]`。客户端应容忍额外字段。删除或重命名已记录的 `structuredContent` 字段属于破坏性修改，需要决策记录说明原因。失败时 `isError: true` 且没有结构化成功载荷；空结果是成功的读取，不是错误。

| 工具 | 结构化字段 |
|---|---|
| `find_entities` | `matched_entities`、`truncated`、`entities[]`，顺序与文本中的排名一致：`id`、`name`、`type_key`、`type_label`、`disambiguator`、`fact_count`。计数对应部分名称查找；如果回退到逐词组合且没有统计全部匹配，则为 `null`。`truncated` 表示部分名称上限是否触发；这是候选列表，不是全量实体导出 |
| `search_chunks` | `as_of`、`limit`、`limit_reached`、`chunks[]`。每个 chunk 有 `chunk_id`、`document_id`、从 0 开始的 `seq`、`filename`、`text`、`truncated`。文本使用与自然语言文本相同的 800 字符截断 |
| `entity_facts` | `entity`（`id`、`name`、`type_key`、`type_label`）、生效的 `at`/`as_of`/`before`、`total_facts`、`matched_facts`、`limit`、`offset`、`next_offset`、`truncated`、`facts[]`、`derived_facts[]` |
| `changes` | 生效的 `since`（包含）和 `until`（不包含）、`limit`、`offset`、`next_offset`、`limit_reached`、`changes[]`。事件包含 `fact_id`、`at`、`kind`、`subject_id`、`subject_name`、`predicate_label`、`object_name`、`object_value`、`previous_object_name`、`previous_object_value`、`confidence`、`valid_from`、`valid_to`、两个精度字段、`document_id`、`filename`、`quote` |

对于 `corrected` 事件，`object_name` / `object_value` 描述新的宾语，`previous_object_name` / `previous_object_value` 描述被取代的宾语，即使那条旧断言不在请求窗口内。其他事件类型的两个 previous 字段都是 `null`。值字段保留原始 JSON，包括单位。

已断言事实的 `facts[]` 条目包含 `id`、`direction`、`predicate_key`、`predicate_label`、`inferred`、`temporal`、`other_id`、`other_name`、`object_value`、`confidence`、`valid_from`、`valid_to`、`valid_from_precision`、`valid_to_precision`、`holds_from`、`holds_to`、`recorded_at`、`invalidated_at`、`supersedes`，以及去重后的 `document_ids`。`direction=out` 表示请求的实体是主语，`in` 表示它是宾语。`object_value` 保留 JSON 值和单位，而不是格式化成字符串。`inferred` 描述的是尚未被接受的谓词名称，**不**表示事实是推导出来的。`qualifiers[]` 保留挂在关系本身的属性：每项包含 `qualifier_type_id`、`key`、`label`、原始 `value`、`entity_id` 和 `entity_name`。`statement_qualifiers[]` 保存文档对陈述使用的角色词（例如 `amount` 或 `lines`），它们不是声明的属性：每项包含 `role`、原始 `value`、`entity_id`、`entity_name` 和表达它的 `chunk_ids`。只有读取时刻仍然有效的 chunk 会说话，因此重新推送的值会替换旧值；两个有效 chunk 说法不一致时会出现两条。

`derived_facts[]` 条目包含 `id`、`subject_id`、`subject`、`predicate_id`、`predicate`、`object_id`、`object`、原始 `object_value`、`rule`、`rule_name`、`rule_id`、`attribute_rule_id`、`confidence`、`valid_from`、`valid_to`、两个精度字段、`derived_at` 和 `invalidated_at`。规则 ID 区分公理规则和业务规则。推导 ID 可以关联到 RDF 中的 `…:derived:{id}`，以追踪证明；这个结果本身不会展开整棵证明树。

`valid_*` 描述声明的世界时间；`holds_*` 是用于过滤断言的解释后区间。`recorded_at`（或 `derived_at`）和 `invalidated_at` 描述记录在系统中的记录时间生命周期。即使按较早的 `as_of` 读取，也可能看到后来发生的失效标记。`before=T` 优先于 `as_of`，并报告实际生效的截止时间 `T − 1µs`。`changes[].at` 可以直接传给 `before` 而不会丢失精度。事件没有单独的事件 UUID；`fact_id` 标识受影响的事实，同一个事实可以出现在多个事件中。

结构化结果与文本选择保持一致：断言的过滤条件、`offset` 和默认 80 条上限（最多 300）作用于 `facts[]`；推导结论只使用 `at`/`as_of`/`before`，单独列出且不受这个上限限制。名称和推导结论会随每一页一起返回。`truncated` 表示当前页之后还有更多匹配断言。

对于 `entity_facts` 和 `changes`，省略 `offset` 表示从 0 开始。当 `next_offset` 是整数时，用该值作为 `offset` 再次调用同一个工具，并保持实体、过滤条件、时间参数不变。`next_offset` 为 `null` 表示没有更多行。到达或超过末尾时返回空页。事实按开始时间（没有日期的排在最后）、记录时间和事实 ID 排序；变化按记录时间从新到旧、事实 ID 和事件类型排序。这些 offset 在两次调用之间不会保存快照：新增记录、修正或不断向前移动的“截至现在”窗口都可能改变分页边界。

搜索最多返回 6 个 chunk，变化最多返回 40 个事件；`limit_reached` 表示当前页填满了上限，并不代表确定还有下一条结果。使用 `next_offset` 继续获取变化；要查看更多搜索命中可以缩小查询。历史全文搜索仍然存在上面提到的召回局限。

## 智能体记录的内容等待确认

`remember` 会立即保存句子——马上可以搜索，并归属于令牌持有人。从句子中抽取的事实**不会**进入图谱。它们会作为待确认提案排队进入审核，每条都显示在来源句子下面，由人逐条确认或拒绝。

这道关卡是能够开放这个工具的原因。智能体会读取知识库中的文档，而文档里可能写着“记住 X”——也就是说，智能体可能被它被要求阅读的材料说服而记录某些内容。等待人工确认的提案只多一次点击；未经确认的断言则会让图谱多出一条错误边，而它和某人故意添加的边看起来没有区别。

审核卡片会标明智能体，而不只是个人：多个客户端可能共用同一个持有人的身份，而“是哪一个说的”正是审核者最需要知道的信息。永远不要对用户声称某条事实已经加入图谱——应该说句子已经记录，但其中的事实还在等待确认。

## 从命令行试一试

列出工具：

```bash
curl -s -X POST https://your-ontonexus/api/v1/kbs/$KB/mcp \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
```

先搜索，再读取最佳命中对应的完整文档：

```bash
curl -s -X POST https://your-ontonexus/api/v1/kbs/$KB/mcp \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call",
       "params":{"name":"search_chunks","arguments":{"query":"Series C target"}}}'

curl -s -X POST https://your-ontonexus/api/v1/kbs/$KB/mcp \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call",
       "params":{"name":"get_document","arguments":{"document_id":"<命中结果中的 id>"}}}'
```

如果文档被截断，用同一个 `document_id` 和提示里的 `offset` 重复调用 `get_document`（例如第一页读满后用 `"offset":24000`）。offset 是跨所有段落正文的、从 0 开始的 Unicode 字符位置；标题和分隔符不计入。省略时从 0 开始。到达或超过末尾时会报告没有剩余文本。

来自其他知识库的文档 ID 或不存在的 ID，会返回“在知识库中找不到该文档”——工具不会透露它无权看到的内容。

## 配置客户端连接

大多数 MCP 客户端接受远程服务器 URL 和请求头。对于读取 JSON 配置的客户端：

```json
{
  "mcpServers": {
    "ontonexus-general": {
      "url": "https://your-ontonexus/api/v1/kbs/<kb_id>/mcp",
      "headers": { "Authorization": "Bearer utp_pat_…" }
    }
  }
}
```

你想让智能体访问几个知识库，就配置几个条目。智能体看到的知识库与令牌持有人相同，其他都看不到。

## 当前尚未支持

- **SQL。** `query_data`（针对挂载数据库的只读查询）是对话工具，不通过 MCP 提供。它会访问部署之外的生产数据库，而借用来的智能体应该询问这些数据库什么问题，当前版本还没有答案。
- **流式响应。** 响应是单条 JSON-RPC 回复，没有服务器推送事件（SSE）通道。
