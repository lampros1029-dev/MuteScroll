#!/usr/bin/env node
// Writes a tiny GGUF v3 model (llama architecture, F32, random weights, SentencePiece vocab with
// byte fallback) for runtime smokes that must not download a real model (ULTRAPLAN 4.1).
// It answers nonsense, which is all a load, health, completion and embedding smoke needs.
//   node scripts/release/tiny-gguf.mjs --out <file.gguf> [--embd 32] [--layers 1] [--seed 7]
// About 70 KB with the defaults.
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const T = { U32: 4, I32: 5, F32: 6, BOOL: 7, STRING: 8, ARRAY: 9 };
const GGML_F32 = 0;
const ALIGN = 32;

class Writer {
  constructor() {
    this.parts = [];
    this.length = 0;
  }
  push(buf) {
    this.parts.push(buf);
    this.length += buf.length;
  }
  u32(v) {
    const b = Buffer.alloc(4);
    b.writeUInt32LE(v);
    this.push(b);
  }
  i32(v) {
    const b = Buffer.alloc(4);
    b.writeInt32LE(v);
    this.push(b);
  }
  u64(v) {
    const b = Buffer.alloc(8);
    b.writeBigUInt64LE(BigInt(v));
    this.push(b);
  }
  f32(v) {
    const b = Buffer.alloc(4);
    b.writeFloatLE(v);
    this.push(b);
  }
  str(s) {
    const bytes = Buffer.from(s, "utf8");
    this.u64(bytes.length);
    this.push(bytes);
  }
  pad() {
    const rest = this.length % ALIGN;
    if (rest) this.push(Buffer.alloc(ALIGN - rest));
  }
  buffer() {
    return Buffer.concat(this.parts);
  }
}

/** Deterministic small weights (xorshift32). */
function rng(seed) {
  let x = seed >>> 0 || 1;
  return () => {
    x ^= x << 13;
    x >>>= 0;
    x ^= x >>> 17;
    x ^= x << 5;
    x >>>= 0;
    return (x / 0xffffffff - 0.5) * 0.2;
  };
}

/** The vocabulary: <unk>, <s>, </s>, 256 byte tokens, then a few whole words. */
export function tinyVocab() {
  const tokens = ["<unk>", "<s>", "</s>"];
  const types = [2, 3, 3]; // UNKNOWN, CONTROL, CONTROL
  for (let i = 0; i < 256; i += 1) {
    tokens.push(`<0x${i.toString(16).toUpperCase().padStart(2, "0")}>`);
    types.push(6); // BYTE
  }
  for (const w of ["▁", "▁hello", "▁world", "▁the", "▁a", "▁sourdough", "▁salt", "▁γεια", "▁κόσμε", "e", "o", "l"]) {
    tokens.push(w);
    types.push(1); // NORMAL
  }
  const scores = tokens.map((_, i) => (types[i] === 1 ? -i : 0));
  return { tokens, types, scores };
}

/** Builds the GGUF bytes. */
export function tinyGguf({ embd = 32, layers = 1, heads = 4, ff = 64, ctx = 512, seed = 7 } = {}) {
  const { tokens, types, scores } = tinyVocab();
  const vocab = tokens.length;
  const headDim = embd / heads;
  if (!Number.isInteger(headDim)) throw new Error("embd must be a multiple of heads");
  const kv = [
    ["general.architecture", T.STRING, "llama"],
    ["general.name", T.STRING, "MuteScroll tiny smoke model"],
    ["general.alignment", T.U32, ALIGN],
    ["llama.context_length", T.U32, ctx],
    ["llama.embedding_length", T.U32, embd],
    ["llama.block_count", T.U32, layers],
    ["llama.feed_forward_length", T.U32, ff],
    ["llama.attention.head_count", T.U32, heads],
    ["llama.attention.head_count_kv", T.U32, heads],
    ["llama.rope.dimension_count", T.U32, headDim],
    ["llama.attention.layer_norm_rms_epsilon", T.F32, 1e-5],
    ["llama.vocab_size", T.U32, vocab],
    ["tokenizer.ggml.model", T.STRING, "llama"],
    ["tokenizer.ggml.tokens", T.ARRAY, [T.STRING, tokens]],
    ["tokenizer.ggml.scores", T.ARRAY, [T.F32, scores]],
    ["tokenizer.ggml.token_type", T.ARRAY, [T.I32, types]],
    ["tokenizer.ggml.unknown_token_id", T.U32, 0],
    ["tokenizer.ggml.bos_token_id", T.U32, 1],
    ["tokenizer.ggml.eos_token_id", T.U32, 2],
    ["tokenizer.ggml.add_bos_token", T.BOOL, true],
  ];
  const tensors = [
    ["token_embd.weight", [embd, vocab], "rand"],
    ["output_norm.weight", [embd], "one"],
    ["output.weight", [embd, vocab], "rand"],
  ];
  for (let l = 0; l < layers; l += 1) {
    tensors.push(
      [`blk.${l}.attn_norm.weight`, [embd], "one"],
      [`blk.${l}.attn_q.weight`, [embd, embd], "rand"],
      [`blk.${l}.attn_k.weight`, [embd, embd], "rand"],
      [`blk.${l}.attn_v.weight`, [embd, embd], "rand"],
      [`blk.${l}.attn_output.weight`, [embd, embd], "rand"],
      [`blk.${l}.ffn_norm.weight`, [embd], "one"],
      [`blk.${l}.ffn_gate.weight`, [embd, ff], "rand"],
      [`blk.${l}.ffn_down.weight`, [ff, embd], "rand"],
      [`blk.${l}.ffn_up.weight`, [embd, ff], "rand"],
    );
  }

  const w = new Writer();
  w.push(Buffer.from("GGUF", "latin1"));
  w.u32(3);
  w.u64(tensors.length);
  w.u64(kv.length);
  const value = (type, v) => {
    if (type === T.U32) w.u32(v);
    else if (type === T.I32) w.i32(v);
    else if (type === T.F32) w.f32(v);
    else if (type === T.BOOL) w.push(Buffer.from([v ? 1 : 0]));
    else if (type === T.STRING) w.str(v);
    else if (type === T.ARRAY) {
      const [elemType, items] = v;
      w.u32(elemType);
      w.u64(items.length);
      for (const item of items) value(elemType, item);
    } else throw new Error(`type ${type}`);
  };
  for (const [key, type, v] of kv) {
    w.str(key);
    w.u32(type);
    value(type, v);
  }
  const next = rng(seed);
  const blobs = [];
  let offset = 0;
  for (const [name, dims, fill] of tensors) {
    const count = dims.reduce((a, d) => a * d, 1);
    const data = Buffer.alloc(count * 4);
    for (let i = 0; i < count; i += 1) data.writeFloatLE(fill === "one" ? 1 : next(), i * 4);
    w.str(name);
    w.u32(dims.length);
    for (const d of dims) w.u64(d);
    w.u32(GGML_F32);
    w.u64(offset);
    blobs.push(data);
    offset += data.length;
    const rest = offset % ALIGN;
    if (rest) {
      blobs.push(Buffer.alloc(ALIGN - rest));
      offset += ALIGN - rest;
    }
  }
  w.pad();
  for (const blob of blobs) w.push(blob);
  return w.buffer();
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const arg = (name, fallback) => {
    const i = process.argv.indexOf(`--${name}`);
    return i > 0 ? process.argv[i + 1] : fallback;
  };
  const out = arg("out");
  if (!out) {
    console.error("usage: node scripts/release/tiny-gguf.mjs --out <file.gguf> [--embd 32] [--layers 1] [--seed 7]");
    process.exit(2);
  }
  const bytes = tinyGguf({ embd: Number(arg("embd", 32)), layers: Number(arg("layers", 1)), seed: Number(arg("seed", 7)) });
  mkdirSync(path.dirname(path.resolve(out)), { recursive: true });
  writeFileSync(out, bytes);
  console.log(`${out}: ${bytes.length} bytes`);
}
