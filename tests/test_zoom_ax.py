from rikugan.zoom_ax import ZoomSpeakerTracker


def test_parse_zoom_tile_description():
    name, active = ZoomSpeakerTracker.parse_tile_description(
        "Sarah Chen, Computer audio unmuted, Video on, active speaker"
    )
    assert name == "Sarah Chen"
    assert active is True

    name2, active2 = ZoomSpeakerTracker.parse_tile_description(
        "David Kim, Computer audio muted, Video off"
    )
    assert name2 == "David Kim"
    assert active2 is False


def test_zoom_speaker_lag_compensation_ring_buffer():
    tracker = ZoomSpeakerTracker(default_speaker="Interviewer")
    tracker.record("Alice", ts=10.0)
    tracker.record("Bob", ts=12.0)
    tracker.record("Bob", ts=12.5)
    # Utterance at [12.9, 14.0] shifted by -0.9s -> [12.0, 13.1] => Bob
    assert tracker.speaker_for_window(12.9, 14.0) == "Bob"
