#!/usr/bin/env node
// OntoNexus 公开测评语料结构校验器。
//
// 用法：
//   node scripts/bench/validate-corpus.mjs
//   node scripts/bench/validate-corpus.mjs --corpus redocred-100
//   node scripts/bench/validate-corpus.mjs --corpus redocred-100 --sample 2
//
// 校验语料、答案卷和本体是否自洽、是否能被 typed.mjs 直接读取；不需要服务端和模型。

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const argv = process.argv.slice(2);
const getArg = (name, fallback = null) => {
  const i = argv.indexOf(name);
  return i >= 0 && i + 1 < argv.length ? argv[i + 1] : fallback;
};
const CORPUS = getArg("--corpus", "redocred-100");
const SAMPLE = Number(getArg("--sample", "0"));
const TYPES = new Set(["PER", "ORG", "LOC", "TIME", "NUM", "MISC"]);
const BANNED = [/\x75\x74\x6f\x70\x69\x61/i, /\x64\x65\x65\x70\x6c\x65\x74\x68\x65/i];

const errors = [];
const fail = (msg) => errors.push(msg);
const readJson = (rel) => JSON.parse(fs.readFileSync(path.join(HERE, rel), "utf8"));
const corpus = readJson(`corpora/${CORPUS}.json`);
const truth = readJson(`truth/${CORPUS}.json`);
const ontology = readJson("truth/redocred-ontology.json");

// --- ontology ---
const props = new Map();
for (const p of ontology.properties || []) {
  if (!p.key || props.has(p.key)) fail(`本体属性 key 缺失或重复: ${JSON.stringify(p.key)}`);
  props.set(p.key, p);
  for (const t of [...(p.domains || []), ...(p.ranges || [])]) {
    if (!TYPES.has(t)) fail(`本体属性 ${p.key} 出现未知类型 ${t}`);
  }
  if (!p.domains?.length || !p.ranges?.length) fail(`本体属性 ${p.key} 的 domains/ranges 为空`);
}

// --- corpus / truth alignment ---
if (!corpus.source || typeof corpus.source !== "string") fail("corpus.source 缺失");
if (!Array.isArray(corpus.docs) || corpus.docs.length === 0) fail("corpus.docs 为空");
if (!Array.isArray(truth.docs) || truth.docs.length !== corpus.docs.length)
  fail(`truth.docs 数量 ${truth.docs?.length} 与 corpus.docs 数量 ${corpus.docs?.length} 不一致`);

const corpusFiles = [];
for (const [i, doc] of (corpus.docs || []).entries()) {
  if (!doc.filename || !doc.title || !doc.text) fail(`corpus.docs[${i}] 缺少 filename/title/text`);
  if (corpusFiles.includes(doc.filename)) fail(`corpus 文件名重复: ${doc.filename}`);
  corpusFiles.push(doc.filename);
  if (!/^[a-z0-9._-]+\.txt$/i.test(doc.filename || "")) fail(`文件名不合法: ${doc.filename}`);
  for (const re of BANNED) if (re.test(JSON.stringify(doc))) fail(`corpus.docs[${i}] 命中禁用词 ${re}`);
}
const truthByFile = new Map();
const sentenceCache = new Map();
const sentencesOf = (file) => {
  if (!sentenceCache.has(file)) {
    const text = corpus.docs.find((d) => d.filename === file)?.text || "";
    sentenceCache.set(file, text.split(/(?<=[.!?])\s+/).filter(Boolean));
  }
  return sentenceCache.get(file);
};

let factTotal = 0, sameTotal = 0, crossTotal = 0;
let entityMentions = 0;
const uniqueEntities = new Map();
const typeMentions = new Map();
const typeUnique = new Map();
const usedProps = new Map();
const factCounts = [];

for (const [i, doc] of (truth.docs || []).entries()) {
  const cdoc = corpus.docs[i];
  if (!cdoc || doc.filename !== cdoc.filename) fail(`truth.docs[${i}] filename 与 corpus 不一致`);
  if (truthByFile.has(doc.filename)) fail(`truth 文件名重复: ${doc.filename}`);
  truthByFile.set(doc.filename, doc);
  if (!Array.isArray(doc.entities) || doc.entities.length === 0) fail(`${doc.filename}: entities 为空`);
  if (!Array.isArray(doc.facts) || doc.facts.length === 0) fail(`${doc.filename}: facts 为空`);
  const text = cdoc?.text || "";
  const sents = sentencesOf(doc.filename);
  const names = [];

  for (const [j, ent] of (doc.entities || []).entries()) {
    if (!TYPES.has(ent.type)) fail(`${doc.filename} 实体 ${j}: 未知类型 ${ent.type}`);
    if (!Array.isArray(ent.names) || !ent.names.length || ent.names.some((n) => typeof n !== "string" || !n.trim()))
      fail(`${doc.filename} 实体 ${j}: names 非法`);
    names.push(ent.names?.[0]);
    for (const n of ent.names || []) {
      if (n && !text.includes(n)) fail(`${doc.filename} 实体名未出现在正文: ${n}`);
    }
    entityMentions += 1;
    typeMentions.set(ent.type, (typeMentions.get(ent.type) || 0) + 1);
    const key = `${ent.type}:${ent.names?.[0]}`;
    if (!uniqueEntities.has(key)) {
      uniqueEntities.set(key, true);
      typeUnique.set(ent.type, (typeUnique.get(ent.type) || 0) + 1);
    }
  }

  const seenFacts = new Set();
  for (const [k, f] of (doc.facts || []).entries()) {
    const where = `${doc.filename} fact#${k}`;
    if (!Number.isInteger(f.h) || f.h < 0 || f.h >= (doc.entities?.length || 0)) fail(`${where}: h 越界`);
    if (!Number.isInteger(f.t) || f.t < 0 || f.t >= (doc.entities?.length || 0)) fail(`${where}: t 越界`);
    if (typeof f.same_sentence !== "boolean") fail(`${where}: same_sentence 不是布尔值`);
    const p = props.get(f.r);
    if (!p) fail(`${where}: 属性 ${f.r} 不在本体中`);
    const hType = doc.entities?.[f.h]?.type;
    const tType = doc.entities?.[f.t]?.type;
    if (p) {
      if (!p.domains.includes(hType)) fail(`${where}: 主语类型 ${hType} 不在 ${f.r} domains ${p.domains}`);
      if (!p.ranges.includes(tType)) fail(`${where}: 宾语类型 ${tType} 不在 ${f.r} ranges ${p.ranges}`);
    }
    const fkey = `${f.h}|${f.r}|${f.t}`;
    if (seenFacts.has(fkey)) fail(`${where}: 重复事实 ${fkey}`);
    seenFacts.add(fkey);
    const hn = doc.entities?.[f.h]?.names?.[0] || "";
    const tn = doc.entities?.[f.t]?.names?.[0] || "";
    const co = sents.some((s) => s.includes(hn) && s.includes(tn));
    if (f.same_sentence !== co)
      fail(`${where}: same_sentence=${f.same_sentence} 但与句中共同出现=${co} 不一致 (${hn} / ${tn})`);
    factTotal += 1;
    if (f.same_sentence) sameTotal += 1; else crossTotal += 1;
    usedProps.set(f.r, (usedProps.get(f.r) || 0) + 1);
  }
  factCounts.push(doc.facts.length);
}

for (const f of corpusFiles) if (!truthByFile.has(f)) fail(`corpus 文档没有对应答案: ${f}`);

if (errors.length) {
  console.error(`FAIL (${errors.length})`);
  for (const e of errors.slice(0, 30)) console.error(" -", e);
  if (errors.length > 30) console.error(` ... 另有 ${errors.length - 30} 条`);
  process.exit(1);
}

const avg = factCounts.reduce((a, b) => a + b, 0) / factCounts.length;
const sortedProps = [...usedProps.entries()].sort((a, b) => b[1] - a[1]);
const sortedTypes = (m) => [...m.entries()].sort((a, b) => b[1] - a[1]).map(([k, v]) => `${k}=${v}`).join(" ");

console.log("PASS");
console.log(`语料文件: scripts/bench/corpora/${CORPUS}.json`);
console.log(`来源: ${corpus.source}`);
console.log(`文档: ${corpus.docs.length} 篇 · 答案卷 ${truth.docs.length} 篇 · 事实 ${factTotal} 条（同句 ${sameTotal}，跨句 ${crossTotal}）`);
console.log(`每篇事实: 最少 ${Math.min(...factCounts)} · 平均 ${avg.toFixed(1)} · 最多 ${Math.max(...factCounts)}`);
console.log(`实体: 文档内出现 ${entityMentions} 次 · 去重 ${uniqueEntities.size} 个`);
console.log(`实体类型（去重）: ${sortedTypes(typeUnique)}`);
console.log(`属性覆盖: ${usedProps.size}/${props.size} · 域值类型校验全部通过`);
console.log(`常用属性: ${sortedProps.slice(0, 8).map(([k, v]) => `${k}×${v}`).join(" ")}`);

if (SAMPLE > 0) {
  console.log("\n抽查样例:");
  for (let i = 0; i < Math.min(SAMPLE, corpus.docs.length); i++) {
    const doc = corpus.docs[i];
    const tr = truth.docs[i];
    console.log(`\n[${i}] ${doc.filename} — ${doc.title}`);
    console.log(doc.text);
    console.log(`实体 ${tr.entities.length} · 事实 ${tr.facts.length}: ` +
      tr.facts.slice(0, 4).map((f) =>
        `${tr.entities[f.h].names[0]} -${f.r}-> ${tr.entities[f.t].names[0]} (${f.same_sentence ? "同句" : "跨句"})`
      ).join("; ") + (tr.facts.length > 4 ? " …" : ""));
  }
}
