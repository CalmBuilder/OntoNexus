# 第三阶段步行知识第二次模拟审核

2026-12-19 · SIM-WALK-2 · 工程助手模拟复核

8 条修订稿仅通过离线复核测试，均不授予个人运动许可。原始知识仍为 pending。未改生产审批或数据库。按[第一轮复核](rehab-source-review.md)和[原文快照](../../crates/ontonexus-reason/tests/rehab/sources.json)保留原编号，以版本区分修订稿。

## 来源与修订规则

|原编号|修订范围|例外转交字段|补充依据|
|---|---|---|---|
|KY-EXERCISE-000252|2 型糖尿病老年人的步行计划可进入个体化活动评估。不能据此授予步行许可。|medical_restriction|[Types and classifications of physical activity / exercise precautions](https://pmc.ncbi.nlm.nih.gov/articles/PMC6908414/)|
|KY-CONTRA-000009|急性失代偿心衰的常规训练暂停自动处理。专科照护路径另行复核，不能按严重程度直接裁定。|specialist_pathway|[Exercise screening and contraindications table](https://pmc.ncbi.nlm.nih.gov/articles/PMC10847087/)|
|KY-CONTRA-000063|心衰康复训练评估中正在发生的不稳定心绞痛触发拦截。既往史不代替当前状态。|assessment_replaced|[Exercise screening and contraindications table](https://pmc.ncbi.nlm.nih.gov/articles/PMC10847087/)|
|KY-CONTRA-000065|心衰康复训练评估中当前发热触发拦截。感染史不代替当前发热，复评后重新判断。|assessment_replaced|[Exercise screening and contraindications table](https://pmc.ncbi.nlm.nih.gov/articles/PMC10847087/)|
|KY-CONTRA-000155|老年髋部骨折初次固定术后即刻，可提交按耐受程度负重选项供复核。证据有限，不能替代个体医嘱。|specific_restriction|[Weight bearing, limited strength](https://new.aaos.org/globalassets/quality-and-practice-resources/hip-fractures-in-the-elderly/hipfxcpg.pdf#page=50)|
|KY-CONTRA-000299|髋部骨折术后次日的辅助活动需核实物理治疗评估和内外科限制。该条不决定助行器型号或负重级别。|medical_restriction, surgical_restriction|[CG124 1.7.1](https://www.nice.org.uk/guidance/CG124/chapter/recommendations)|
|KY-CONTRA-000296|跌倒高风险者的防跌倒锻炼应复核监督强度或小组规模。优先核对已有个体计划。|individual_plan|[Exercise intervention and cognition assessment](https://academic.oup.com/ageing/article/51/9/afac205/6730755)|
|KY-CONTRA-000328|认知受损老年人的防跌倒计划需纳入本人和照护者意见。不能直接推出必须全程陪护。|individual_plan|[Exercise intervention and cognition assessment](https://academic.oup.com/ageing/article/51/9/afac205/6730755)|

[结构化规则](../../examples/kangyang/review/walking-v2.json)中的年龄下限 65 岁、人群收窄、流程拦截和例外转交由项目定义。适用时点分当前评估、术后即刻、术后次日。相对观察区间含起点、不含终点，不能用来推算医嘱期限。项目推理模块计算条件交集，测试适配器核对时段、例外和缺项。when 必须全部命中，unless 任一明确为是即转例外，未知不能当作否。通过仅指可复核。

## 新病例核对

规则文件先锁定，SHA-256 为 5031e68b457e3e90a3ba2c6dc9761e603230a06209f8dbbb9d1f36df4c4f53fc。执行函数锁定后仅追加测试模块声明。再检索以下新来源，Europe PMC 标记两文为 CC BY。手工改写摘要与选定测试问题，未做前瞻性双盲。先运行[输入](../../crates/ontonexus-reason/tests/rehab/new_cases.json)，再读[文献对照](../../crates/ontonexus-reason/tests/rehab/new_reference.json)。

|来源|核对项|真实输入结果|原文观察|
|---|---|---|---|
|R7 [Klima，图 1 相关病例](https://pmc.ncbi.nlm.nih.gov/articles/PMC8333165/)，86 岁|155 初次固定后|缺个体限制评估|术后早期借助助行器、有人协助，按耐受程度负重|
|R8 [Sato 等，图 2 相关病例](https://pmc.ncbi.nlm.nih.gov/articles/PMC13495498/)，87 岁|155 初次固定后|缺个体限制评估|有负重训练，所选片段未明确负重级别|
|同一 R8|299 次日辅助活动|缺内科和外科限制评估|记录次日开始负重训练|

2 人 3 项均待补资料，未将已发生的治疗倒填为事前许可。缺失限于所选材料。另做合成对照，明确无限制进入复核，有限制转例外，到期不适用。其余六条只有工程边界验证。优先补充治疗决定前记录的限制、患侧和复评时间。第三阶段业务验收未通过，未启动第四阶段。

## 复跑

执行 `cargo test --locked --offline -p ontonexus-reason --test walking_v2 -- --nocapture --test-threads=1`。8 条均检查年龄、起止时间、阶段、条件不匹配、缺项和例外。默认推理回归 127 项通过，2 项外部数据测试默认忽略。
