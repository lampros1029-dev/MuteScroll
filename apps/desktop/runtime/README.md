# MuteScroll Desktop runtime (llama.cpp)

Pinned tag: `b13465` (see `LLAMA_TAG`). Amendment 1: `releases/latest` is the stable `v1.2.0`,
which has no Windows assets, so the named build `b13465` (published 18 Dec 2026, commit `42d85ab2d`)
is the pin. The Windows x64 Vulkan asset and its SHA-256 are in `../resources/components.toml`.

| File | Source | Size | SHA-256 |
|---|---|---|---|
| `llama-b13465-bin-win-vulkan-x64.zip` | GitHub release asset digest | 31,011,026 | `1cdabd06…624acd1` |
| `embeddinggemma-2-Q8_0.gguf` | ggml-org/embeddinggemma-2-GGUF @ `6ea3e3a` (HF `lfs.oid`) | 309,855,456 | `2188ac1d…40b09135` |
| `Qwen3.5-2B-Q4_K_M.gguf` | unsloth/Qwen3.5-2B-GGUF @ `f6d5376` (HF `lfs.oid`) | 1,280,835,840 | `aaf42c8b…14699223` |
| `multilingual-reranker-small-v1.2-Q8_0.gguf` | Q-P1NG/multilingual-reranker-small-GGUF @ `a0e2e10` (HF `lfs.oid`) | 164,358,208 | `fdc769dc…af27478d` |

## Clean PCs need the Visual C++ runtime

The official Windows zip imports `msvcp140.dll`, `vcruntime140.dll` and `vcruntime140_1.dll`.
A PC without the Microsoft Visual C++ 2015–2022 x64 runtime fails to start `llama-server.exe`
with `0xC0000135`; the supervisor reports that as "missing a Windows component". The installer
(lane L7) copies those three DLLs from the pinned VS redist folder next to `llama-server.exe`
(plan 4.1); the manifest lists them under `requires_vc_runtime`. The dev PC already has the
runtime installed system-wide. The zip ships its own `libomp.dll`.

## Getting the files on a dev PC

Only the app's own downloader is used (resume, SHA-256, atomic rename):

```powershell
Set-Location D:\MuteScroll\apps\desktop
. .\scripts\dev-env-xwin.ps1 -TargetDir D:\msd-targets\runtime
$env:MSD_DATA_ROOT = "D:\msd-dev-data"
cargo run -p msd-components --example fetch_components
```

Layout under `<data root>\components`: `runtime\llama-b13465\llama-server.exe` (unpacked, with a
`.mutescroll-installed.json` marker), `models\<file>.gguf` with a `.sha256` sidecar written after
verification, `downloads\<id>.part` + `.part.json` while a download is incomplete.

## Server flags (plan 4.4, checked against `llama-server --help` of b13465)

- chat: `-m <file> -c <4096|8192> --fit on --fit-target 1024 -np 1 --jinja --reasoning-budget 0
  --no-mmproj --cache-prompt -t <physical cores> -dev <VulkanN|none> --host 127.0.0.1
  --port <random> --api-key <random 256-bit> --no-webui`
- embed: `-m <file> --embeddings --pooling mean -c 2048 -b 2048 -ub 2048 -np 1 --no-mmproj
  -t <max(2, cores/2)> -dev none …` (always CPU, below-normal priority)

The working directory is the models folder and `-m` is the bare ASCII file name, so a Greek
profile path never reaches argv. The key is redacted from `logs\llama-<role>.log`.

## Measured on the dev PC (i5-11400F, 6 cores, 16 GB, GTX 1660 SUPER 6 GB), 23 Dec 2026

From `cargo test -p msd-runtime --test real_models -- --ignored --nocapture`
(report in `D:\msd-tmp\runtime\real-models-report.json`):

- `--list-devices`: `Vulkan0: NVIDIA GeForce GTX 1660 SUPER (6180 MiB, 5411 MiB free)`.
- Embeddings (CPU): server start 12 s cold; three texts in 0.4 s; 768-d, unit norm.
- Chat on Vulkan0 (two runs, 10:35 and 18:30): the first generation after a load compiles GPU
  pipelines (12–15 s to first token); after that 0.3–0.6 s to first token, 250–690 prompt and
  90–103 generated tokens/s, in English and Greek. The runtime therefore runs a 2-token warm-up
  after loading, and the benchmark measures after a warm-up. Model load took 31 s and 54 s
  (the PC was busy with other builds).
- Chat on CPU (10:35 run): about 1 s to first token, about 190 prompt and 12 generated tokens/s.
  In later runs the memory guard refused the CPU load because other work left less than
  2.1 GB of RAM available, which is the intended behaviour.

### 24 Dec 2026 (00:40), full pass including `start_models` / `shutdown`

The PC was busy (other lanes compiling, 1.8 GB RAM available at the start):

- Embeddings (CPU): server start 22 s; three texts in 0.35 s; 768-d; cosine of the query
  "How much does the studio cost?" with the English answer 0.84, the Greek answer 0.78, an
  unrelated sentence 0.67.
- Chat on Vulkan0: load 50 s; first question after the load 3.5 s to first token; then English
  0.38 s to first token, 355 prompt and 103 generated tokens/s; Greek 0.42 s, 696 and 102.
- Chat on CPU: load 4 s; English 0.76 s to first token, 177 and 9 tokens/s; Greek 1.35 s,
  140 and 11.
- `start_models(D:\msd-dev-data)`: tier T3, both slots published, benchmark 26.5 s
  (GPU 101 generated tokens/s against CPU 9.8, outputs agree) → `chosen: gpu` in
  `state\bench.json`; chat streamed from `models().chat()`; `shutdown()` left no process.

Two fixes came out of the 23–24 Dec runs:

- The first generation after a load gets a 180 s first-token limit (`chat::COLD_FIRST_TOKEN`),
  because Vulkan pipeline compilation took over 30 s (the plan's GPU limit) on the busy PC and
  the warm-up was cancelled.
- A benchmark that measured neither device (warm-up timeout plus the memory guard refusing the
  CPU run) is no longer stored and no longer moves chat to the CPU; the planned device stays
  and the benchmark runs again at the next start (`models::bench_choice`).

## Downloads keep the PC awake on AC power only

While a component downloads, the download thread holds
`SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` when Windows reports AC power,
re-checks the power source every 30 s, and clears it on battery or when the download ends
(`msd_components::power`, plan 4.3 and 6.7).
