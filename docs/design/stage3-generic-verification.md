# 第三阶段通用化整改与风机验证

2026-12-20 · dev · 适用于受限的虚拟档案演练。保留第三阶段授权与模拟签署边界。生产个人档案读入、真实设备控制和第四阶段均未开启。

## 接入新行业

1. 在知识库定义行业本体、字段、事实及支持或禁止规则。为不同来源保留独立证据。无需在候选引擎中加入行业名称。
2. 参考[风机模板](../../examples/virtual-profiles/equipment.v1.json)，由授权员在审阅总览配置场景版本、用途、字段类型、单位、换算与显示名。也可给该 JSON 增加 command=define，提交现有虚拟档案接口。模板读数仍是演练值，保存后不可变。先建含自定义字典和换算的模板，再发布同场景的知识快照。
3. 选择业务场景和用途，审核来源、配置各候选支持与限制的作用范围，冻结并发布。签发读取、执行、复核、发布、历史等独立授权。决策后先看全量依据，交付仅含允许项。变更字段或含义时建新版本，原授权不会自动扩大。

|整改|落地与边界|
|---|---|
|规则解耦|[规则扩展](../../crates/ontonexus-store/src/knowledge_snapshots/extensions.rs)负责选择带明确版本标记的格式。来源约束、年龄、时段、例外与 hold 由复核包实现。普通规则走原裁定流程。新增既有算子能表达的行业无需修改引擎。新增规则语言或算子仍需开发。|
|验收隔离|[数据适配器](../../crates/ontonexus-store/src/virtual_profiles/catalog/bench.rs)仅在显式启用基准特性时参与编译。两个来源同时注入会被拒绝。默认服务只使用模板样例。模型验证和设备规则装配位于测试目录。|
|字段配置|新增迁移 0144。部署环境 ONTONEXUS_VIRTUAL_FIELD_LIMIT 控制新模板和规则包字段上限，默认和硬上限均为 64。字典、换算信息随相关快照冻结，离线工具对应校验原始读数和换算结果。|
|展示配置|支持场景、用途、档案与规则字段的自定义名称，界面同时保留代号。源字段与目标字段分开查找，旧模板沿用内置翻译。|
|跨行业验证|真实模型抽取规范，测试程序按独立答案核对并使用项目 API 导入、审核和发布。默认服务与真实 Chromium 完成三账号验证，另从数据库回读并比对。|

自定义枚举使用 enum_ 开头的单位代号和 choices，包含 2 到 64 个不同的英文代号。missing 专指缺失。字典不能在同一模板中自相矛盾。state_v1 保留旧三种状态。自定义换算使用正整数 factor，范围 1 至 999999，目标值等于原始值乘以倍数。旧内置换算和同单位换算不可覆盖。新增单位的物理含义须由业务人员核实，系统不推断量纲，不处理偏移或非线性换算。

## 实测记录

两次通过项目 LlmClient 调用 DeepSeek 的 deepseek-flash。只发送虚构风机规范，未发送档案、授权、报告或真实个案。模型分别提取出点检 120 分钟、润滑 150 分钟、振动阈值 4 和锁定状态 locked。测试程序核验后组装规则并通过接口发布。模型调用、接口准备与浏览器操作分段执行。模型不做最终裁定，页面没有增加自动发布入口。

|人工预期|实测|
|---|---|
|点检允许|5 个周期，每周期 30 分钟，换算为 150 分钟，达到 120 分钟。|
|润滑排除|达到 150 分钟，但状态 locked 命中专属禁止项 Lock，未影响点检。|
|振动检测资料不足|velocity 无读数，未补零，也未使用知识库示例值。|

两次运行分别为 01a2917b-0973-7b81-bf47-0543224afa2a 和 01a2917f-f750-79a3-b3f0-466547c4684a。最终快照 01a2917f-b55b-7680-b6b9-267ef67554a6 的报告 SHA-256 为 `c8bd1bbaf4408ad3313836ed15653926c06411a36ca143f764809054de8747f6`，交付正文 SHA-256 为 `d037fa78b667520e39506ce220c6e4126f9a320b5c9219038cdcdfa05131a963`。

桌面 Chromium 授权员、提交人、复核人分别登录，检查授权、执行、模拟签署、发布、历史一致性、切库隔离及撤权后自动关闭，重开交付为 403。另在表单新建独立模板，重复枚举被阻止，自定义值、名称与倍数落库。数据库报告、签署记录及发布记录与浏览器相符，交付仅含 Inspect。未接入真实风机。

服务端知识与虚拟流程回归 46 项通过，5 个显式场景默认跳过。风机浏览器种子、UCI 287 行走记录、R7/R8 及 R9 另行运行通过。旧混合场景浏览器种子本轮未运行。存储专项 7 项、离线验收 17 项、前端 371 项通过。前端构建通过，仍有大分块提示。原始测试记录、两次模型输出、合成设备数据库回读和浏览器截图在本机 docs/第三阶段通用化_风机验证.zip。

## 复跑

使用本机独立的 PostgreSQL 17 加 pgvector 空库 virtual_browser_test，连接地址必须为 127.0.0.1。先配置 ONTONEXUS_DATABASE_URL、ONTONEXUS_TEST_REQUIRE_DB=1、ONTONEXUS_VIRTUAL_PROFILES=true、ONTONEXUS_DECISION_PREVIEW=true、独立数据目录与服务端口。前端构建后用 ONTONEXUS_WEB_DIST 指向 web/dist。不要连接现有业务库。

```sh
umask 077
export E2E_DIR="$(mktemp -d)"
export EQUIPMENT_DRAFT="$E2E_DIR/draft.json"
export VIRTUAL_TEST_PASSWORD="$(openssl rand -hex 24)"
# 环境中需有 DEEPSEEK_API_KEY，显式触发一次计费请求。可改用归档中的已核对草案。
cargo test --locked -p ontonexus-llm --test equipment_draft -- --ignored --nocapture
cargo test --locked -p ontonexus-server seed_virtual_browser -- --ignored --nocapture --test-threads=1
```

另启动默认编译的服务端，设置测试输出的 BROWSER_KB、OTHER_KB、E2E_BASE、本机 CHROME_PATH 及 Playwright 依赖。浏览器操作不需要模型凭据。

```sh
VIRTUAL_EQUIPMENT_TEST=1 node scripts/virtual_profiles_browser.cjs > "$E2E_DIR/browser.log"
VIRTUAL_FORM_TEST=1 node scripts/virtual_profiles_browser.cjs
```

在隔离库按 browser.log 中的运行编号读取下列一行 JSON，保存为 proof.json，再运行 `python3 scripts/bench/check_equipment.py proof.json "$E2E_DIR/browser.log"`。保留 proof 仅供隔离核验。

```sql
SELECT jsonb_build_object('snapshot',to_jsonb(s),'report',d.report,
       'report_sha256',d.report_sha256,'review',to_jsonb(v),'publication',to_jsonb(p))
FROM virtual_decision_reports d
JOIN knowledge_snapshots s ON s.kb_id=d.kb_id AND s.id::text=d.report->>'snapshot_id'
JOIN virtual_decision_reviews v ON v.kb_id=d.kb_id AND v.run_id=d.run_id
JOIN virtual_decision_publications p ON p.kb_id=d.kb_id AND p.run_id=d.run_id
WHERE d.run_id=:'run_id';
```
