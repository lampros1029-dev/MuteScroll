# Answer smoke eval, 24 December 2026

Review finding R3-M6 asked for an answer eval. The D18 corpus, its questions and its pass gates stay the operator's (R3-M4). This is a smoke eval over the public set only. It measures and sets no gate.

## How it runs

```text
cd apps/desktop
cargo test -p msd-llm --test answer_eval -- --ignored --nocapture
```

- Test: `crates/msd-llm/tests/answer_eval.rs`. It is ignored by default and skips when the runtime or the model is missing.
- Corpus: `apps/desktop/eval/public`. There are 8 transcripts. The 42 questions in `gold.json` are 36 answerable and 6 unanswerable, in English and Greek, and 3 of them cross languages. The gold spans are seconds. A cited passage is relevant when its time span overlaps a gold span of the same file by at least 30% of the shorter interval, the same rule `gold.json` states.
- Path: the product's own. `msd_engine::Engine` imports the transcripts and builds `answer_context` (tier `t3`, as the runtime picks on the GPU). Then `msd_llm::answer` runs with Qwen3.5-2B Q4_K_M on the pinned llama.cpp b13465 `llama-server.exe` (Vulkan0, ctx 8192). It goes through `msd_runtime::ManagedServer` and `LlamaChat`, with the product's launch flags, Stop and limits. The embedder is not started, so retrieval is the engine's lexical path.
- Unanswerable questions are normally refused before the model. To measure the model's own refusal, each one also goes to the model with the engine's closest passages (up to 3, confidence forced to high). un-crypto had no closest passage, so only 5 of the 6 could be forced.
- Output: `<MSD_TEST_ROOT>/answer-eval.json`, with one row per question (status, passages with their file, window and focused span, citations, badges, numbers outside the corpus, timings, text) and the totals. The runs below wrote to `D:\msd-tmp\wave3\AI-answers-mcp\eval1` … `eval4`. Runs 1 to 3 went through `cargo test`. Run 4 started the built test binary directly, because another cargo build was running. That binary was built from this tree before two clippy-only edits (`is_multiple_of` and one `println!` argument), which change no behaviour.

## What is measured

| Measure | Meaning |
|---|---|
| Citation markers that name a passage | Every `[n]` in the reply exists (no `missing_source` badge). |
| Answers that cite | Answered questions with at least one valid `[n]`. |
| Cited window holds a gold span | A cited passage, as the model read it, overlaps the gold span. |
| Open at hits a gold span | The cited passage after `focus.rs` moved it to one line (what "Open at" opens) overlaps the gold span. |
| Unanswerable refused | Refused before the model (lexical floor) or by the model. |
| Refused by the model with the closest passages | The forced pass above. |
| `number_not_found`, `number_wording` | Number badges from `verify.rs`, including the new unit and wording check. |
| Number in no transcript | A number in the reply (digits or words) whose value is in none of the 8 transcripts. This is an independent check of the verifier. |
| Greek answers in Greek | Greek questions answered in Greek with no `language_mismatch`. |

## Results

Runs 1 and 2 used PROMPT_V 2. Run 1 lacked the window and forced-refusal measures, so its window row is empty. Run 3 is PROMPT_V 3. Run 4 is PROMPT_V 3 plus the question-weighted focus and the sentence support check.

| Measure | Run 1 (v2) | Run 2 (v2) | Run 3 (v3) | Run 4 (v3 + focus, support) |
|---|---|---|---|---|
| Citation markers that name a passage | 39/42 | 39/42 | **42/42** | 42/42 |
| Answers that cite | 31/33 | 32/33 | 32/33 | **33/33** |
| Cited window holds a gold span | — | 31/33 | 31/33 | **33/33** |
| Open at hits a gold span | 25/33 | 25/33 | 25/33 | **30/33** |
| Answerable questions with a gold span retrieved | 32/36 | 33/36 | 33/36 | 33/36 |
| Unanswerable refused | 6/6 (all before the model) | 6/6 | 6/6 | 6/6 |
| Refused by the model with the closest passages | — | 5/5 | 5/5 | 5/5 |
| Answerable questions refused | 3/36 | 3/36 | 3/36 | 3/36 |
| Answers with `number_not_found` | 0/33 | 1/33 | 0/33 | 0/33 |
| Answers with `number_wording` | 1/33 | 2/33 | 1/33 | 1/33 |
| Answers with a number in no transcript | 0/33 | 1/33 | 0/33 | 0/33 |
| Answers flagged `unsupported` | 2/33 | 1/33 | 1/33 | 0/33 |
| Greek answers in Greek | 16/16 | 16/16 | 16/16 | 16/16 |

First token was about 0.4 to 1 s and a whole answer about 1 to 2.5 s on Vulkan0. A few outliers took 18 to 27 s while other groups' builds held the memory. The model stayed loaded for the whole run.

## What the runs showed, and what changed

1. **Citations of passages that do not exist (fixed in the prompt, PROMPT_V 3).** For Greek questions the engine often returned one long passage (for example `el-school.txt` 0 to 206 s). The 2B model then numbered its sentences `[1]`, `[2]`, `[3]` as if each line were a source (`el-to-var`, `el-di-num2`, `el-sc-para`, `el-sc-num`). This is the same fault R3-M6 saw in summaries ("cites [3] when only 2 sources exist"). Every answer, map and summary request now ends its source block with `prompt::citable`, for example "There is one source. Cite it as [1] and cite no other number." Valid citations went from 39/42 to 42/42.
2. **A unit added next to a number (fixed in the verifier; prompt rule added).** Run 2 and run 3 reproduced the R3-M6 case: `en-sl-quote` said "a cool room around eighteen degrees Celsius", and the transcript says "eighteen degrees". `verify.rs` now flags it as `number_wording`: "The answer says "eighteen degrees Celsius", but the quoted lines say "eighteen degrees works for". Check the wording next to the number." The answer and summary rules now also say "never add a unit the source does not give". The 2B model still added "Celsius" in runs 3 and 4, and the badge caught it both times. That is the one `number_wording` badge in each of those runs.
3. **A computed number (fixed in the prompt; already caught).** In run 2 `en-br-num` wrote "a total of seven hundred fifty grams of flour and water". The numbers are 500 and 375, so the sum is wrong as well. `number_not_found` flagged it. Rule 3 now says "Never convert, round, add up or translate numbers", and the sum did not come back in run 3.
4. **Numbers written as words.** The corpus writes most numbers as words ("three hundred seventy-five grams", "two hundred fifty degrees", "forty-five minutes"). Before this change, an answer that wrote `500` for "five hundred" would get `number_not_found`. Digits and number words now count as the same value in English and Greek (`18` = `eighteen` = `δεκαοκτώ`/`δεκαοχτώ`, `εκατόν είκοσι` = 120, `τρία κόμμα πέντε τοις εκατό` = 3.5%). One badge is a judgment call. In runs 1 and 2, `en-pr-acr` wrote "twelve dollars per month" and got `number_wording`. The transcript says "Nine dollars a month", then "We raised the plan to twelve dollars". The month is implied but never said next to "twelve", so the badge is a fair "check the wording". No other number badge in runs 1 to 4 was false.
5. **"Open at" one line late (fixed in `focus.rs`).** The cited window held the gold span in 31 of 33 answers, but the focused line hit it in only 25. When one passage backs several sentences, focus picked the line that matched all citing sentences together. Lines with numbers often won (`en-br-para` opened at the salt line, not the rest line), and so did the line of the one sentence that carried the `[n]` (`en-pr-num2` opened at the cancellations line, not churn). Focus now also weighs the question's words twice (`focus_cited_for`). A question in another language changes nothing. In run 4, Open at hit the gold span in 30 of 33 answers, up from 25, and the cited window held it in all 33.
6. **A fluent sentence the passage does not contain (fixed in the verifier).** In run 3 `el-di-var` asked "ΠΟΣΕΣ ΦΟΡΕΣ ΟΣΠΡΙΑ" in capitals. The model answered with a sentence about a "corridor programme", the free market and EU law, cited it `[1]`, and got no badge. `verify::check_support` now marks `unsupported` any cited sentence with at least 6 content words when under a quarter of them appear in its cited passages in the same language. Paraphrases, short sentences and answers in another language are not flagged (unit tests). It raised no badge on any run-4 answer (0/33). Runs 1 and 2 answered this question correctly, so the capitals do not cause the fault every time. In run 4 the same question got a sentence about fish from the right passage, not about legumes. The passage does contain that sentence, so no check can flag it. Questions in Greek capitals stay weak with the 2B model.

## Summary check with PROMPT_V 3

`tests/real_model.rs` ran once on the same model after the change (`D:\msd-tmp\wave3\AI-answers-mcp\real.log`). It passed: English and Greek answers, Stop within 2 s, and a map-reduce summary of a 40-part transcript in 11.6 s with progress reported.

The summary was 1 opening sentence and 4 bullets, under the cap of 7. It cited parts that do not hold the facts. The price is in part 6 and was cited `[10]`; the discount is in part 12 and was cited `[22]`. The new support check flagged both sentences and the opening sentence as `unsupported`. All three are true positives. "Onboarding steps up to 33" got `number_wording`, because the transcript says "step 33", not "up to 33".

## What it does not show

- Retrieval is lexical here because the embedder is off. The 3 answerable questions that were refused are the 3 cross-language ones (`x-desal`, `x-legumes`, `x-sleep-hours`), and that is expected without dense retrieval. With EmbeddingGemma running they would reach the model.
- One sample per question at temperature 0.2. The figures move a little between runs: `el-di-var` was right in runs 1 and 2 and made up in run 3.
- The public set is synthetic and small. It is no substitute for the operator's D18 corpus or the R3-M4 gates. Whole-transcript summaries are not in this eval; `tests/real_model.rs` covers one.
- `legacy-el-kept` ("κρατησαμε τα λογια") gets passages from three transcripts, and the model writes about the other two. It is still cited and in Greek, so no badge fires. A reranker or a stricter floor (R3-M5) is the place to fix that.
- The MCP `ask` tool in `msd-mcp` (`engine_backend.rs`) builds its own prompt and verifier. These changes do not cover it.
