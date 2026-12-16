# OntoNexus · 元图中枢 品牌包

- **英文名**：OntoNexus（Onto(logy) + Nexus）
- **中文名**：元图中枢（元 = 本体与元模型，图 = 知识图谱，中枢 = 企业知识基础设施）
- **定位**：企业级本体驱动的可信知识图谱平台
- **标语**：以本体立图，以证据立信 / *Ontology-driven. Evidence-backed.*
- **英文描述**：Enterprise ontology-driven trusted knowledge graph

## 图形

图形是一个由六个节点围成的**本体六边形（O）**，代表本体闭环与概念格：

- 左半圈琥珀色：valid time——事实在现实中成立的时间
- 右半圈青绿色：recorded time——系统记录与获知它的时间；两色合围成完整的 O，表示双时态闭环与可信
- 中央白色节点和三条辐射边：图谱事实节点与本体连接（Nexus / 中枢）
- 顶部白色节点：证据锚点；整体可读作六边形本体网络，也呼应“OntoNexus”的首字母 O 与连接中枢

## 色彩

| Token | 色值 | 用途 |
|---|---|---|
| Ink | `#0B1118` | 深色底、浅底字标与图标底色 |
| Bone | `#F4F7FB` | 深色底文字与节点 |
| Valid time · Amber | `#F2B441`（浅底 `#D99A1F`） | valid time / 事实成立 |
| Record time · Teal | `#4FD1C5`（浅底 `#17A99B`） | recorded time / 认知记录 |
| Slate | `#8B9BB0` | 次要文字、辅助线 |

## 字体

- 英文字标：Lato Light（Onto）+ Lato Bold（Nexus）
- 中文字标：Noto Sans CJK SC（元图中枢）
- 所有 SVG 内的文字均已转为轮廓，不依赖本机字体

## 文件

| 文件 | 说明 |
|---|---|
| `brand-sheet.png` | 品牌总览：锁合、图标、色板、字体、banner |
| `logo-dark.svg` | 深色底横向锁合（透明底） |
| `logo-light.svg` | 浅色底横向锁合（带深色圆角图标） |
| `mark.svg` / `favicon.svg` | 圆角方形应用图标（已同步 `web/public/favicon.svg`） |
| `mark-glyph-dark.svg` | 透明底图形，浅色节点，用于深色背景 |
| `mark-glyph-light.svg` | 透明底图形，深色节点，用于浅色背景 |
| `banner.svg` / `banner.webp` | 2000×480 README / 官网横幅（`assets/banner.webp` 为同一张） |
| `README.md` | 本说明 |

## 使用规范

- 图形最小尺寸 16px（favicon 可用），四周留白不少于图形宽度的 25%
- 保持左琥珀 / 右青绿的双色语义，不要给标志加渐变、投影或改变节点结构
- 浅色底使用 `logo-light.svg` 或 `mark-glyph-light.svg`，深色底使用 `logo-dark.svg` 或 `mark-glyph-dark.svg`
