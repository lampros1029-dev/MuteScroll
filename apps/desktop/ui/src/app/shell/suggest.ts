/**
 * Suggested first searches for "Ask your library" (ULTRAPLAN 1.3 step 6, 6.3):
 * the library's most distinctive words, from term statistics alone (no model).
 *
 * Each transcript is one document. A word scores by BM25-style weight: how
 * often it appears in a transcript (saturated, k1 = 1.2) times how rare it is
 * across transcripts (IDF), summed over the transcripts. Words said more than
 * once rank first. Very short words, numbers and common English and Greek
 * words are left out. The shown form is the one people wrote most often.
 */

const K1 = 1.2;
const MIN_LENGTH = 4;

const STOP_EN = new Set(
  `about above after again against also always among another anyone anything around because been before
being below between both cannot could didn does doing done down during each else even ever every from
further going gonna have having here hers herself himself into itself just know like little make many
maybe more most much must myself never next none nothing okay once only other others ours ourselves
over own quite rather really right said same says should since some something still such sure take than
that thats their theirs them themselves then there these they thing things think this those though
through thus today together told too under until upon very want wanna well were what whatever when
where whether which while whom whose will with within without would yeah year years your yours
yourself yourselves speaker kind sort lot lots actually basically literally going yes first second
third last great good thanks thank hello joining start`.split(/\s+/),
);

/** Greek stop words, already in folded form (no accents, final sigma as σ). */
const STOP_EL = new Set(
  `αλλα αλλη αλλο αλλοι αλλωσ αυτα αυτη αυτο αυτοι αυτοσ αυτου αυτων αυτην αυτον γιατι δηλαδη
ειμαι ειναι εισαι ειχε εχει εχουμε εχουν εκει εκεινα εκεινο εκεινοσ ενα εναν ενασ επισησ εσυ εμεισ
εσεισ ετσι ηταν θελω καθε καλα κανει κανουμε καποιο καποιοσ κατι μαζι μετα μεσα μονο μπορει μπορω
ομωσ οπωσ οποτε οταν οτι ουτε πολυ ποτε που πουλυ πριν προσ πωσ σημερα ταση τελοσ τιποτα τοσο τοτε
τωρα υπαρχει ωστε αυτεσ εδω λοιπον ακομα ακομη απλα πραγμα πραγματα ομιλητησ μηπωσ`.split(/\s+/),
);

/** Lower case, accents removed, final sigma folded: the app's normalizer in short. */
export function foldWord(word: string): string {
  return word
    .normalize("NFD")
    .replace(/\p{M}+/gu, "")
    .toLowerCase()
    .replace(/ς/g, "σ");
}

/** Words of a transcript text, without timestamps and "Speaker N" labels. */
export function wordsOf(text: string): string[] {
  const cleaned = text
    .replace(/\[\d{1,2}:\d{2}(?::\d{2})?\]/g, " ")
    .replace(/\bSpeaker\s+\d+\s*:/gi, " ")
    .replace(/Ομιλητής\s+\d+\s*:/g, " ");
  return cleaned.match(/[\p{L}][\p{L}\p{M}'’-]*[\p{L}\p{M}]|[\p{L}]/gu) ?? [];
}

function stop(folded: string): boolean {
  return STOP_EN.has(folded) || STOP_EL.has(folded);
}

/**
 * Up to `count` suggested searches for the given transcript texts.
 * With one transcript every word has the same IDF, so frequency decides.
 */
export function suggestedSearches(texts: string[], count = 3): string[] {
  const docs = texts.filter((text) => text.trim().length > 0);
  if (docs.length === 0) {
    return [];
  }
  const df = new Map<string, number>();
  const tfs: Array<Map<string, number>> = [];
  const forms = new Map<string, Map<string, number>>();
  for (const text of docs) {
    const tf = new Map<string, number>();
    for (const raw of wordsOf(text)) {
      const word = raw.replace(/['’-]+$/u, "");
      const folded = foldWord(word);
      if (folded.length < MIN_LENGTH || stop(folded) || /\d/.test(folded)) {
        continue;
      }
      tf.set(folded, (tf.get(folded) ?? 0) + 1);
      const seen = forms.get(folded) ?? new Map<string, number>();
      const display = word.toLowerCase();
      seen.set(display, (seen.get(display) ?? 0) + 1);
      forms.set(folded, seen);
    }
    for (const key of tf.keys()) {
      df.set(key, (df.get(key) ?? 0) + 1);
    }
    tfs.push(tf);
  }
  const n = docs.length;
  const scores = new Map<string, number>();
  const totals = new Map<string, number>();
  // The transcript where a word is said most, so the picks spread over the library.
  const home = new Map<string, { doc: number; freq: number }>();
  tfs.forEach((tf, doc) => {
    for (const [word, freq] of tf) {
      const docFreq = df.get(word) ?? 1;
      // BM25 IDF: a word in every transcript still counts, just very little.
      const idf = Math.log(1 + (n - docFreq + 0.5) / (docFreq + 0.5));
      const weight = (freq * (K1 + 1)) / (freq + K1);
      scores.set(word, (scores.get(word) ?? 0) + weight * idf);
      totals.set(word, (totals.get(word) ?? 0) + freq);
      const best = home.get(word);
      if (!best || freq > best.freq) {
        home.set(word, { doc, freq });
      }
    }
  });
  // Words said more than once come first; one-off words only fill the gaps.
  const ranked = [...scores.entries()]
    .sort(
      (a, b) =>
        Number((totals.get(b[0]) ?? 0) > 1) - Number((totals.get(a[0]) ?? 0) > 1) ||
        b[1] - a[1] ||
        // On a tie the longer word usually carries more meaning.
        b[0].length - a[0].length ||
        a[0].localeCompare(b[0]),
    )
    .map(([word]) => word);
  // One pick per transcript first, then the next best words.
  const picked: string[] = [];
  const usedDocs = new Set<number>();
  for (const word of ranked) {
    if (picked.length >= count) {
      break;
    }
    const doc = home.get(word)?.doc ?? -1;
    if (!usedDocs.has(doc)) {
      usedDocs.add(doc);
      picked.push(word);
    }
  }
  for (const word of ranked) {
    if (picked.length >= count) {
      break;
    }
    if (!picked.includes(word)) {
      picked.push(word);
    }
  }
  return picked
    .map((word) => {
      const seen = forms.get(word);
      if (!seen) {
        return word;
      }
      return [...seen.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))[0][0];
    });
}
