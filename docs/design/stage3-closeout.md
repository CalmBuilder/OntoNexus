# 第三阶段分支收尾 · 2026-12-20

**后续结论见[第三阶段真实个案补验](stage3-r9-acceptance.md)。以下保留 c6c1cd2 当时的验收缺口与历史证据。**

dev 从 fbb6b8d 完成[验收前审核](stage3-preacceptance.md)提出的两项整改。第三阶段工程开发在此停止，真实个案业务验收未通过。保留模拟复核标记和个人交付限制，未启动后续阶段。

## 改版和工具

- 同库、同用途、同一虚拟场景的后继策略必须保留原必查键。替换或删除需新建场景版本并重新审批。候选策略不能降级。角色改变、取消全局限制、移除局部关联需要变更原因及签批依据，原因随策略审计记录保存。普通知识来源更正保持原流程。并发提交同一前版时一次成功，另一次返回 409。
- [通用工具](profile-intake.md)从已发布快照生成核对表。11 字段两条规则在两种分批顺序和合批下均为两项待复核。9 字段三条规则分批和合批均为三项排除。另一个混合场景中 A 的提示已过期，A 待复核，B 允许。共核对 6 份虚拟报告。用已有测试定义复核，未计入独立业务标定。
- 前端构建通过，存在大分块提示。56 个测试文件共 371 项通过。本次未重跑浏览器。知识与虚拟流程在一次性 PostgreSQL 17 加 pgvector 上回归 45 项通过。开启 rehab-bench 后同组再跑 45 项通过，默认跳过两个浏览器种子和一个公开案例测试，混合种子与公开案例另行运行。推理回归 4 项，离线校验 16 项通过。各轮交叉覆盖，不累加计算通过率。

## 公开个案实测

来源及位置见[公开资料对照](walking-review-v2.md)和[冻结参考表](../../crates/ontonexus-reason/tests/rehab/new_reference.json)。[隔离测试](../../crates/ontonexus-server/src/dataset_import_tests/virtual_profile/decisions/reviews/prepared_review/public_cases.rs)固定输入与参考表的字节摘要。只在显式开启测试特性时，授权后按库、执行人、档案、版本、用途和快照绑定本次观察。共享模板不写入个案读数，未增加线上个人导入接口。

|个案及规则尾号|核实缺少的资料|运行编号|已回读报告 SHA-256|
|---|---|---|---|
|R7 · 155|特定限制|01a2914d-f4a4-7e30-96b5-cfcf7b1cadf3|73890700280c209a58279ed67f7af71e28a44ee1b3948576f1b548cae3f91465|
|R8 · 155|特定限制|01a2914d-f89d-7472-9e1c-a26f3800c34f|7ffbb5d6861a8cce2b61a70aeb6d03c558e2d99f1ca340194ec6ac54d86a0897|
|R8 · 299|内科及外科限制|01a2914d-fd36-7df3-9e36-b3556b7835db|a2160d9ef26d38d40d2f2030c349e7e57c62f9453681e362edf28a35887bc300|

三项都返回资料不足，缺项逐一相符，允许候选为零。批准返回 409，模拟退回成功，发布返回 403。数据库报告与接口回放一致，撤销读取授权后返回 403。运行编号用于核对当次日志，一次性库关闭后不能在线查询。项目模拟签署可代替签署环节，无法补出原文未记录的条件或独立预期。旧病例遮蔽医嘱对照亦未提供额外独立判断。

**未过项**　缺同用途、事前独立标定的允许和排除对照，无法核验正向交付正文。跨库、并发撤权、重试、导出等在真实个案上的整组隔离验证仍缺。未用事后治疗记录推定事前许可。将来取得符合方案第 17 页的材料后，先冻结清单和授权，再在获批环境逐项比对、回读并核对交付与隔离。本分支不继续扩展功能。

## 复跑

公开案例只在隔离环境运行。将 ONTONEXUS_DATABASE_URL 指向本机 127.0.0.1 上一次性空库 rehab_test，设置 ONTONEXUS_TEST_REQUIRE_DB=1。不要连接业务库。每次新运行的编号和报告摘要都会变化。

```sh
cargo test --locked --offline -p ontonexus-server --features rehab-bench public_cases_through_release -- --ignored --nocapture --test-threads=1
cargo test --locked --offline -p ontonexus-reason --test walking_v2 --test rehab_review
python3 -m unittest discover -s scripts/bench -p 'test*intake*.py'
```

本机 docs/第三阶段分支收尾_20261220.zip 留存演练模板、对应虚拟快照、工具和复跑摘要。仓库保留源码与脱敏索引。
