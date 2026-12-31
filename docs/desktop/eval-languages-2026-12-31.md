# Six languages: results of 31 December 2026

Follows `eval-results-2026-12-25.md`. The app now also speaks Spanish, German, French and
Portuguese (decision D37). This page says how well search and answers work in them, and how that was
measured.

## Questions

| Set | Transcripts | Questions | Answerable | Used for |
|---|---|---|---|---|
| Public (`eval/public`) | 8, English and Greek | 42 | 36 | CI gates, unchanged |
| Practice (`eval/languages/gold.json`) | 8, two per new language | 50 | 38 | every choice below |
| New (`eval/languages-held-out.json`) | the same 8 | 36 | 28 | read once with the finished app, then used to find the last two causes |

An agent wrote the talks (about 290 words, three minutes each) and the questions: exact quotes,
numbers, keywords without accents, paraphrases, other word forms, and a few across languages. No
native speaker has checked them.

The app run is the real thing: the release build in an empty profile, all 16 transcripts in one
library, the downloaded models, and every question typed into the app's own commands. "Right line"
means that the cited source opens at the line that holds the answer.

## Answers in the app

| | Practice and public (74) | New questions (28) |
|---|---|---|
| Answered in the language of the question | 74 of 74 | 26 of 26 answered |
| Opens at the right line, before these changes | 45 | not read |
| Opens at the right line, when the new questions were first read | 67 | 18 |
| **Opens at the right line, now** | **66** | **23** |
| Questions without an answer: refused | 16 of 18 | 8 of 8 |

The model words its answers a little differently every time, so these figures move by themselves.
Asked three times each on 31 December, the app of this table opened 23, 19 and 23 of the 28 new
questions at the right line, and the app after the review fixes 23, 22 and 21. The 74 practice
questions, asked once more after the fixes: 65. The questions without an answer were refused as
often as before (16 of 18 and 8 of 8). A difference of three or four in one run says nothing.

The 18 of 28 is the honest figure for questions nobody had tuned on. The 23 comes after a change
that those questions led to, so a new set is needed to confirm it.

By language, now (practice, then new): English 22 of 23 and 1 of 2, Greek 14 of 17, Spanish 9 of 9
and 5 of 6, German 8 of 8 and 5 of 7, French 7 of 8 and 7 of 7, Portuguese 6 of 9 and 5 of 6.

## Search alone

`msd-eval`, the app's own ranking and meaning model, without the reranker, eight talks:

| | es | de | fr | pt | across languages |
|---|---|---|---|---|---|
| Practice: right passage found and shown | 9 of 9 | 8 of 8 | 8 of 8 | 9 of 9 | 4 of 4 |
| New: right passage found and shown | 5 of 6 | 6 of 7 | 7 of 7 | 6 of 6 | 2 of 2 |

These talks are short, so a passage is often a whole talk: the table says that the right talk is
found, not that the shown part holds the answer. In the app the shown part held it for 36 of 38
practice and 20 of 28 new questions; the usual miss is the right talk first, at another minute.

English and Greek did not get worse: public set Recall@5 1.000 and MRR@10 0.954 (0.972 and 0.938 on
25 December), no answerable question refused. Search refuses 3 of the 6 unanswerable ones there
(5 before): small libraries now show more weak matches, marked as such. The answers still refuse all 6.

## What changed

- **Which line a source opens at.** The small model writes a true sentence and sometimes the number
  of the neighbouring source. A number is corrected only when another passage, in the sentence's
  language, holds most of its words and every number it states; words and numbers of the answer never
  change. For a talk in another language the search model picks the line by meaning (right in 8 of 9
  answers, 3 by words), for 4 seconds at most.
- **What the answer is written from.** Passages the reranker finds fifty times less relevant than the
  best one no longer reach the answer model. On the private set one of 343 questions lost its answer
  this way; at a twentieth instead of a fiftieth it was four.
- **The first question after a start** waits for the installed model instead of hearing that there is
  none, and the model is loaded once instead of twice.

## Speed on the development PC

i5-11400F, GTX 1660 SUPER, everything on a 7,200 rpm disk.

| | Before | Now |
|---|---|---|
| First answer of a new install | 80 s | 35 to 41 s |
| Question about 2 s after a later start | "not ready" | answered in 12 to 14 s |
| Later answers, middle | 2 to 4 s | 2 to 4 s |

While another program copied 80 MB/s from the same disk, the first answer took 60 to 105 s. It still
came. One of about 350 questions got no answer: the graphics card stopped answering for 30 s, the app
said that it took too long, restarted its engine, and the next question worked. The cause is not known.

## Limits

- A model of this size still mixes things up. Its number and wording checks flag much of that, not all.
- A library with six languages is the hardest case. Most people will have one or two.
- Transcripts in other languages can be added; search and answers in them are not tested.
- The interface, help, legal note and samples in the four new languages need a native reader (D37).
