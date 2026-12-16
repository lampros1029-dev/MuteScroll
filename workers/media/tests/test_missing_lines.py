from mutescroll_media.asr.groq import _parse_verbose_json
from mutescroll_media.asr.missing_lines import restore_missing_lines
from mutescroll_media.models import Segment, Word


def said(text: str, start: float = 0.0) -> list[Word]:
    return [Word(start + i, start + i + 0.8, token) for i, token in enumerate(text.split())]


def payload(segments: list[dict], words: list[Word]) -> dict:
    return {
        "language": "modern greek (1453-)",
        "duration": 60.0,
        "segments": [{"avg_logprob": -0.1, "no_speech_prob": 0.0, **s} for s in segments],
        "words": [{"word": w.text, "start": w.start, "end": w.end} for w in words],
    }


def test_an_empty_line_gets_its_words_back_one_line_per_sentence() -> None:
    words = said("Όσο γίνεται. Είναι πολύ σημαντικό. Τα κόμματα ετοιμάζονται. Δεν θα σπάσει")
    out = _parse_verbose_json(
        payload(
            [
                {"start": 0.0, "end": 1.5, "text": " Όσο γίνεται."},
                {"start": 1.5, "end": 8.0, "text": ""},
                {"start": 8.0, "end": 11.0, "text": " Δεν θα σπάσει"},
            ],
            words,
        )
    )
    assert [s.text for s in out.segments] == [
        "Όσο γίνεται.", "Είναι πολύ σημαντικό.", "Τα κόμματα ετοιμάζονται.", "Δεν θα σπάσει",
    ]  # fmt: skip
    assert [s.start for s in out.segments] == [0.0, 2, 5, 8.0]


def test_a_line_cut_to_a_number_is_replaced_and_takes_the_word_lost_at_its_edge() -> None:
    words = said("του επόμενου έτους το οποίο θα είναι σημαντικό για τους 27 ηγέτες. Και ευρωεκλογές.")
    segments = [
        Segment(0.0, 3.9, "του επόμενου έτους"),
        Segment(3.9, 12.0, "27 27"),
        Segment(12.0, 14.0, "Και ευρωεκλογές."),
    ]
    assert [s.text for s in restore_missing_lines(segments, words)] == [
        "του επόμενου έτους", "το οποίο θα είναι σημαντικό για τους 27 ηγέτες.", "Και ευρωεκλογές.",
    ]  # fmt: skip


def test_a_response_whose_lines_and_words_agree_is_left_alone_even_when_times_drift() -> None:
    words = said("one two three four five six seven eight")
    segments = [Segment(0.0, 1.0, "one two three four"), Segment(1.0, 8.0, "five six seven eight")]
    assert restore_missing_lines(segments, words) == segments


def test_an_empty_line_without_words_stays_out_of_the_transcript() -> None:
    out = _parse_verbose_json(
        payload([{"start": 0.0, "end": 2.0, "text": "hello there"}, {"start": 2.0, "end": 9.0, "text": " "}], said("hello there"))
    )
    assert [s.text for s in out.segments] == ["hello there"]


def test_text_invented_over_silence_is_still_dropped_and_not_rebuilt() -> None:
    words = said("Thank you for watching this video")
    out = _parse_verbose_json(
        payload([{"start": 0.0, "end": 6.0, "text": "Thank", "avg_logprob": -1.2, "no_speech_prob": 0.95}], words)
    )
    assert out.segments == ()


def test_a_long_sentence_breaks_at_a_comma() -> None:
    words = said("a b c d e f g h i j, k l m n.")
    assert [s.text for s in restore_missing_lines([Segment(0.0, 20.0, "")], words)] == ["a b c d e f g h i j,", "k l m n."]
