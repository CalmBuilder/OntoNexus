# OntoNexus 公开测评语料（`redocred-100`）

这是 OntoNexus 自建的公开测评语料，用于 `scripts/bench/typed.mjs` 的类型图对齐、抽取与问答评测。语料完全由本仓库生成并维护（合成企业知识文档，确定性 seed = 1），不依赖或包含任何第三方测评语料。

## 文件

| 文件 | 说明 |
|---|---|
| `scripts/bench/corpora/redocred-100.json` | 100 篇英文企业知识文档（`filename` / `title` / `text`） |
| `scripts/bench/truth/redocred-100.json` | 与语料逐篇对应的答案卷：实体列表与金标三元组 |
| `scripts/bench/truth/redocred-ontology.json` | 评测本体：95 条属性，含 `label` / `description` / `domains` / `ranges` |
| `scripts/bench/truth/redocred-typed.questions.json` | 配套的 11 条能力问题（供 `competency.mjs` 使用） |
| `scripts/bench/validate-corpus.mjs` | 离线结构校验与抽查脚本（不需要服务端和模型） |

## 数据规模与覆盖

| 指标 | 数值 |
|---|---:|
| 文档数 | 100 |
| 答案卷文档数 | 100 |
| 金标事实 | 668 条（同句 626，跨句 42） |
| 每篇事实数 | 5 – 8 条，平均 6.7 条 |
| 文档内实体出现 | 679 次 |
| 去重实体 | 126 个：MISC 44、TIME 39、ORG 17、PER 16、LOC 10 |
| 使用到的本体属性 | 20 / 95（域/值域类型校验全部通过） |
| 常用属性 | P159 headquarters ×80、P17 country ×63、P108 employer ×61、P50 author ×61、P577 publication date ×61、P123 publisher ×60、P31 instance of ×44、P27 citizenship ×41 |

文档类型与数量：

- 组织简介 15 篇、组织报告 15 篇
- 人物简介 16 篇、人物工作 16 篇
- 作品/项目 15 篇、作品/项目简介 14 篇
- 城市 5 篇、国家 4 篇

语料围绕 15 个虚构组织、16 位人物、15 个作品/项目、5 座城市和 5 个国家构造；同一实体跨多篇文档反复出现，便于测量跨文档实体消解与关系积累。日期采用明确的日/月/年或年份写法，属性关系保持与 `redocred-ontology.json` 的定义域/值域一致。

## 数据结构

### 语料 `corpora/redocred-100.json`

```json
{
  "source": "OntoNexus public benchmark corpus (self-authored, synthetic, seed 1)",
  "seed": 1,
  "docs": [
    {
      "filename": "ontonexus-000.txt",
      "title": "Helios Robotics",
      "text": "Helios Robotics is a robotics company headquartered in Alderport, Norland. ..."
    }
  ]
}
```

### 答案卷 `truth/redocred-100.json`

每篇文档的 `entities` 是文档内实体表，`facts` 的 `h` / `t` 是 `entities` 下标：

```json
{
  "filename": "ontonexus-000.txt",
  "entities": [
    { "names": ["Helios Robotics"], "type": "ORG" },
    { "names": ["Alderport"], "type": "LOC" }
  ],
  "facts": [
    { "h": 0, "r": "P159", "t": 1, "same_sentence": true }
  ]
}
```

`same_sentence` 表示主语名与宾语名是否出现在同一个句子中；该字段由脚本按正文自动判定，用于区分同句与跨句召回。

## 抽查样例

```text
[0] ontonexus-000.txt — Helios Robotics
Helios Robotics is a robotics company headquartered in Alderport, Norland.
Helios Robotics was founded in 2012 in Alderport by Alice Chen.
Alice Chen works for Helios Robotics. Helios Robotics produces Atlas Index.
```

答案卷中对应该文档包含 7 个实体、8 条事实，例如：

- `Helios Robotics -P31-> robotics company`（同句）
- `Helios Robotics -P159-> Alderport`（同句）
- `Helios Robotics -P17-> Norland`（同句）
- `Helios Robotics -P112-> Alice Chen`（同句）
- `Alice Chen -P108-> Helios Robotics`（同句）

跨句样例（`ontonexus-086.txt`）：正文先说 `Atlas Index was created by Alice Chen.`，最后一句说 `Aster Press published the technical report in 2014.`，金标保留 `Aster Press -P123-> Atlas Index` 与 `Atlas Index -P31-> technical report` 两条跨句事实，用来测试跨句推理。

## 使用方法

### 1. 离线校验（无需服务端、无需模型）

```bash
node scripts/bench/validate-corpus.mjs --corpus redocred-100
node scripts/bench/validate-corpus.mjs --corpus redocred-100 --sample 2
```

校验内容：

- 语料与答案卷文件名、数量一一对应
- 文档字段完整、文件名唯一、无重复事实
- 实体的 `names` 都真实出现在正文中，实体类型合法
- 事实索引不越界、属性存在于本体中、主语/宾语类型符合定义域/值域
- `same_sentence` 与正文句子共现一致
- 语料/答案卷中不出现禁用品牌词

`--sample N` 会打印前 N 篇文档及部分金标事实，便于人工抽查。

本次验证结果（2026-12-16）：

```text
PASS
语料文件: scripts/bench/corpora/redocred-100.json
来源: OntoNexus public benchmark corpus (self-authored, synthetic, seed 1)
文档: 100 篇 · 答案卷 100 篇 · 事实 668 条（同句 626，跨句 42）
每篇事实: 最少 5 · 平均 6.7 · 最多 8
实体: 文档内出现 679 次 · 去重 126 个
实体类型（去重）: MISC=44 TIME=39 ORG=17 PER=16 LOC=10
属性覆盖: 20/95 · 域值类型校验全部通过
常用属性: P159×80 P17×63 P108×61 P50×61 P577×61 P123×60 P31×44 P27×41
```

### 2. 运行类型图评测（需要服务端与模型）

前置条件：`ontonexus-server` 已启动并连接可写数据库，工作区已配置对话与嵌入模型；准备好 `BENCH_BASE`、`BENCH_EMAIL`、`BENCH_PASSWORD`（裁判抽样还需要 `BENCH_JUDGE_BASE` / `BENCH_JUDGE_KEY` / `BENCH_JUDGE_MODEL` 或工作区模型配置），环境变量见 `scripts/bench/typed.mjs` 头部。

```bash
# 完整跑一组：新建库 → 装本体 → 灌语料 → 抽取 → 对齐 → 打分
node scripts/bench/typed.mjs --corpus redocred-100 --label ontonexus-1 --judge 200

# 再跑一组（门槛按两轮报）
node scripts/bench/typed.mjs --corpus redocred-100 --label ontonexus-2 --judge 200

# 只对已有库重新打分
node scripts/bench/typed.mjs --kb <knowledge-base-id> --score
```

评测输出包含：

- `gold_recall` / `gold_recall_same_sentence`：金标三元组被类型化事实覆盖的比例（同句与跨句分开）
- `judged precision`：裁判模型抽样判定类型化事实正确的比例
- `entity-pair recall`：开放陈述连上的金标实体对比例
- `typed_facts` / `open_statements` 等规模统计

### 3. 运行能力问题自检（可选）

```bash
BENCH_BASE=http://127.0.0.1:1516 \
BENCH_EMAIL=... BENCH_PASSWORD=... \
BENCH_JUDGE_BASE=... BENCH_JUDGE_KEY=... BENCH_JUDGE_MODEL=... \
node scripts/bench/competency.mjs --kb <knowledge-base-id> \
  --seed scripts/bench/truth/redocred-typed.questions.json
```

## 达到的效果

- **可直接被现有评测链路读取**：字段结构与 `typed.mjs` 读取的语料、答案卷、本体完全兼容，默认 `--corpus redocred-100` 即可使用。
- **数据自洽**：100 篇文档与 100 篇答案卷一一对应，668 条事实全部通过实体、类型、定义域/值域和句子共现校验；无重复事实、无孤立实体名。
- **覆盖同句与跨句**：626 条同句事实用于衡量直接抽取，42 条跨句事实用于衡量跨句推理与实体消解。
- **可重复抽查**：`validate-corpus.mjs` 不需要服务端即可在任意环境做确定性校验；需要真实抽取精度时再运行 `typed.mjs`，按两组结果报告，避免被单次模型波动误导。
- **品牌与来源清洁**：语料为 OntoNexus 自建合成数据，不含上游品牌或第三方版权声明。

> 注：完整 `typed.mjs` 的抽取/对齐跑分依赖运行中的 OntoNexus 服务与所配置的模型端点，本次代码提交验证的是语料结构、答案卷一致性、同句/跨句标注和离线校验；实际召回率/精度会随模型与配置不同而变化，请以运行时输出的 `typed-*.json` 为准。
