import numpy as np
from rikugan.vad_segmenter import AdaptiveVADSegmenter, FRAME_SAMPLES, SAMPLE_RATE, looks_like_complete_english_turn


def _tone(seconds: float, amp: float = 0.08) -> np.ndarray:
    t = np.arange(int(seconds * SAMPLE_RATE), dtype=np.float32) / SAMPLE_RATE
    return (amp * np.sin(2.0 * np.pi * 440.0 * t)).astype(np.float32)


def _silence(seconds: float) -> np.ndarray:
    return np.zeros(int(seconds * SAMPLE_RATE), dtype=np.float32)


def test_fast_semantic_eot_fires_under_450ms():
    events = []
    vad = AdaptiveVADSegmenter(
        "remote",
        on_segment=events.append,
        fast_eot_ms=380,
        normal_eot_ms=700,
    )
    vad.push_float32(_tone(1.2))
    # Simulate complete English question arriving via partial ASR
    vad.update_partial_hint("How did you handle Kafka backpressure in production?")
    vad.push_float32(_silence(0.42))

    finals = [e for e in events if e.is_final]
    partials = [e for e in events if not e.is_final]
    assert len(partials) >= 1
    assert len(finals) == 1
    assert finals[0].reason == "fast_eot"


def test_barge_in_triggers_on_local_mic():
    states = []
    vad = AdaptiveVADSegmenter("me", on_segment=lambda _: None, on_barge_in=states.append, normal_eot_ms=760)
    vad.push_float32(_tone(0.3))
    vad.push_float32(_silence(0.8))
    assert states == [True, False]


def test_complete_english_turn_heuristic():
    assert looks_like_complete_english_turn("Can you describe a challenging system outage?")
    assert not looks_like_complete_english_turn("We are launching our Seoul office this quarter.")
    assert not looks_like_complete_english_turn("Okay.")
    assert not looks_like_complete_english_turn("So when we started migrating the")
