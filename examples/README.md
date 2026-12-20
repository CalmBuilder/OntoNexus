# 案例演示

打开站点顶部的 **文档 → 案例演示**（`/docs/demos`），可以看图谱、下载样例、按步骤核对结果。已有对应图谱时直接搜索实体。要自己复现，请为下表每一行单独建一个受限空库。

| 想验证的问题 | 使用的文件 | 空库中可以核对的结果 |
|---|---|---|
| 亚麻籽粉为什么有两条提示？ | [康养 Excel 小样](../web/public/import-templates/kangyang_tables.xlsx) | 16 个实体，2 条规则命中 3 次 |
| 食物与营养素怎样关联？ | [康养完整示例包](../web/public/import-templates/kangyang-import-template.zip) 解压后的 `bundle/` 目录，五个文件一起上传 | 1,378 个实体，14,079 条关系事实，5 条规则命中 280 次 |
| 风机 A01 为什么要点检，由谁负责？ | [风机巡检台账](./fan-inspection/bundle.json) | 5 台风机，67 个实体，115 条关系事实，7 条规则命中 8 次 |
| 允许、排除、待补资料如何区分？ | [风机决策规则](./fan-inspection/fan-decision.json) 和[档案字段对照表](./virtual-profiles/equipment.v1.json) | 仅导入规则文件，按字段表另建虚拟档案，分角色复核 3 项结果 |

[康养原始数据和说明](./kangyang/README.md)可供核对来源。风机记录和虚拟档案均为合成数据。请勿据此制定个人饮食方案或安排设备作业。详见[风机巡检与决策演练](./fan-inspection/README.md)。
