# 第三阶段补验 · R9 术后早期活动草案

**2026-12-20，第三阶段按项目约定的模拟签署口径通过本例验收。** 适用范围是把已有的康复记录和限制整理成供人复核的活动候选。真实来源、预期冻结、规则执行、数据库回读、模板正文、隔离和撤权均已核对。本次新增的是隔离验收用例，线上个人资料入口和生产交付保持关闭。没有启动第四阶段。

## 验收对象与来源

采用 [Gerges 等的公开病例](https://pmc.ncbi.nlm.nih.gov/articles/PMC12426970/)，[DOI 10.7759/cureus.89966](https://doi.org/10.7759/cureus.89966)，按 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) 将手术后早期至两周的文字改写为六个脱敏字段。只在本机一次性库内回顾核对。取自 [PMC 第一版 XML](https://pmc-oa-opendata.s3.amazonaws.com/PMC12426970.1/PMC12426970.1.xml) 正文第 4、15 段，按 body 中 p 元素从 1 起计数。未使用后续恢复进展更改早期结果。器具评估与居家通行的区别参考 [CMS L33788](https://www.cms.gov/medicare-coverage-database/view/lcd.aspx?lcdid=33788)，不作报销或临床资格判定。

原文 2026-12-20 下载，字节 SHA-256 为 `b6c2e966a897003b9115bc9458db82e8733abd073e6ec43aaf42ec42377d84f3`。输入与预期分开保存。在第一次尝试导入前固定预期，摘要为 `c9e92f89fcee567e3f4671ea0bca30d3d55886729389804e852ae0e9844e5ddc`。医生已选用的器具及后续治疗目标只用于对照，未作为输入。患者已有的不负重要求用作限制依据，测试系统能否执行已有要求。居家字段未见记录，资料不足由项目模拟复核标定。

|候选|事先标定|报告与正文|
|---|---|---|
|手动轮椅活动复核|允许进入草案|功能条件全部命中，正文包含这一项|
|患侧负重步行|排除|命中当前不负重限制，报告给出对应规则，正文未包含|
|确认居家通行条件|资料不足|报告指出缺少 home_clearance，正文未包含|

三项逐项相符，未用执行函数生成预期。SIM-R9-01 为 Codex 项目模拟复核，原作者未签署本系统清单。既有医嘱用于约束执行，不能据此宣称可独立开具医嘱。只验证一个公开个案的三个候选，不能外推临床准确率。原有八条提示规则保持复核边界，R7、R8 仍按缺失处理。

## 运行、复核与隔离

- 执行代码 `c938916f63945863f402bf3808a7397af7e75eb8`，Rust 1.98.1，PostgreSQL 17.12，pgvector 0.8.7，Python 3.13.5，openpyxl 3.1.5。先前同名映射导致五处冲突，预检拦截，未生成决定。改用逐字段说明后首次完整运行 `01a29166-abab-7f21-a78a-a0d209962883` 通过。增加授权版本留存和理由断言后再次通过，保持同一份输入和三项预期。
- 最终运行 `01a29168-b2eb-7f13-a41b-7437dc6b2ab2`，快照 `01a29168-b1d5-7e43-bbc4-dbcc71adf267`。提交前冻结工作簿，SHA-256 为 `8f227a3a4f183423cd3360c483e649b2ce7e0d23249ecdb7f877550c3651e6cb`。数据库回读、受限 API 报告和历史回放一致。报告 SHA-256 为 `7c07fc3bb61e8886a3f4cd00bcd2fc8af4efa01d73b7dda3c3453ac81376a7f2`。
- 模拟签署后，在一次性库内登记发布，交付 API 正文与预览一致，保留 simulation 标记。正文 SHA-256 为 `fe77fd3060e07bf314fe75068f8500a7faa516bbfc5a0d9e1fc82511fd81e2ba`。没有外发。按方案使用最终 API 输出验收，本轮未跑浏览器。
- 跨库报告、交付和回放被拒。成功响应标记 no-store。Turtle、JSON-LD 及 MCP 清单和规则查询未发现所查受限标识。并发撤销发布授权时交付冲突，重试被拒。撤销读取授权后历史、报告和旧执行任务均被拒，报告仍只有一份。留存六个授权版本。缓存核查覆盖 API 响应头和撤权重读。
- 另行回归 R7、R8 三项缺失拦截，同库组合和公共通道两项测试及 16 项离线测试通过。篡改观察文件和已有报告后重新冻结均被拒。

## 受限复跑

仓库只保留脱敏索引与测试程序。受限材料在本机仓库外按用户权限保存，包括首次失败、两次完整运行和原始材料摘要。将受限包解至私有目录，以 ONTONEXUS_REHAB_EVIDENCE 指向含 PMC12426970.xml、expected.json、observations.json 和 review.json 的目录。使用本机 127.0.0.1 上名为 rehab_test 的一次性空库，配置 ONTONEXUS_DATABASE_URL 与 ONTONEXUS_TEST_REQUIRE_DB=1。每次生成新目录和运行编号。

```sh
cargo test --locked --offline -p ontonexus-server --features rehab-bench protected_mobility_acceptance -- --ignored --nocapture --test-threads=1
```

[验收测试](../../crates/ontonexus-server/src/dataset_import_tests/virtual_profile/decisions/reviews/prepared_review/protected_mobility.rs)使用真实的导入、知识审批、快照和决策 API。隔离测试特性仅在授权后绑定本次观察，不向共享模板写入患者数据。[工作簿程序](../../scripts/bench/protected_mobility.py)在提交前绑定新规则编号，结果生成后按原摘要核对。
