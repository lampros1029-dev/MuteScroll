from mutescroll_media.agreement import find_disagreements
from mutescroll_media.models import Segment, UncertainSpan, Word


def line(text: str, start: float = 0.0) -> Segment:
    words = tuple(Word(start + i, start + i + 0.9, w) for i, w in enumerate(text.split()))
    return Segment(start=start, end=start + len(words), text=text, confidence=0.95, words=words)


def flagged(ours: str, theirs: str) -> list[str]:
    return [span.text for span in compare([line(ours)], [line(theirs)])]


def compare(ours: list[Segment], theirs: list[Segment]) -> list[UncertainSpan]:
    return find_disagreements(ours, [w for s in ours for w in s.words], [w for s in theirs for w in s.words])


def test_flags_a_misheard_name_in_the_words_of_the_transcript() -> None:
    spans = compare(
        [line("Neil Armstrong, Buzz Alder and I", 83)], [line("Neil Armstrong, Buzz Aldrin, and I", 83)]
    )
    assert [(s.text, s.reason) for s in spans] == [("Alder", "models_disagree")]
    assert (spans[0].start, spans[0].end) == (86, 86.9)


def test_flags_greek_words_but_not_accents_or_final_sigma() -> None:
    assert flagged("τα άθεα μνημεία τους", "τα αρχαία μνημεία τους") == ["άθεα"]
    assert flagged("ο κόσμος μιλά", "Ο κοσμοσ μιλα.") == []


def test_ignores_case_punctuation_number_words_possessives_and_word_splits() -> None:
    assert flagged("NASA's four engines, built in New-Orleans", "nasa 4 engines built in New Orleans") == []
    assert flagged("sixty ish seconds", "sixtyish seconds") == []


def test_a_changed_number_is_flagged() -> None:
    assert flagged("it costs $10 today", "it costs $100 today") == ["$10"]


def test_a_word_only_the_transcript_has_is_flagged_but_a_long_dropout_is_not() -> None:
    assert flagged("see the launch you", "see the launch") == ["you"]
    assert flagged("one small step for man one giant leap then silence", "then silence") == []


def test_a_word_only_the_second_model_has_adds_nothing() -> None:
    assert flagged("to the moon", "to the moon moon") == []


def test_a_disagreement_over_two_lines_gives_one_span_per_line() -> None:
    ours = [line("we met Anna", 0), line("Pavlou in Athens", 10)]
    theirs = [line("we met Hannah", 0), line("Paul in Athens", 10)]
    assert [s.text for s in compare(ours, theirs)] == ["Anna", "Pavlou"]


def test_no_words_means_no_flags() -> None:
    silent = Segment(start=0, end=1, text="hello", confidence=0.9)
    assert compare([silent], [line("hello")]) == []
    assert compare([line("hello")], []) == []


def test_a_word_that_crosses_the_edge_of_a_line_is_not_a_disagreement() -> None:
    words = (Word(0, 1, "low"), Word(1.2, 2.4, "Earth"), Word(2.5, 3, "orbit"))
    ours = [Segment(0, 2, "low Earth", words=words[:1]), Segment(2, 3, "orbit", words=words[2:])]
    assert find_disagreements(ours, words, words) == []
