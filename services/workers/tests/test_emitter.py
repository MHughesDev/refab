"""Progress pacing (``refab_workers.runtime.Emitter``): at most 4 a second,
at least every 30 s, the fraction never goes down, nothing after the last."""

from __future__ import annotations

import io
import json

import pytest

from refab_workers.protocol import models
from refab_workers.runtime import HEARTBEAT_EVERY_S, Emitter

RUN_ID = "wrk_01JEZ3Q6V8C0000000000000W1"


class Clock:
    def __init__(self) -> None:
        self.now = 1000.0

    def __call__(self) -> float:
        return self.now


@pytest.fixture
def setup():
    out, clock = io.BytesIO(), Clock()
    emitter = Emitter(out, clock)
    emitter.begin(RUN_ID)
    return emitter, out, clock


def lines(out: io.BytesIO) -> list[dict]:
    return [json.loads(line) for line in out.getvalue().splitlines()]


def test_at_most_four_a_second(setup) -> None:
    emitter, out, clock = setup
    for i in range(10):
        emitter.progress("s", 1, 1, i / 10, None)
    assert [m["fraction"] for m in lines(out)] == [0.0]
    clock.now += 0.1
    emitter.tick()
    assert len(lines(out)) == 1
    clock.now += 0.15
    emitter.tick()
    assert [m["fraction"] for m in lines(out)] == [0.0, 0.9]  # the latest, coalesced


def test_heartbeat_repeats_the_last_progress(setup) -> None:
    emitter, out, clock = setup
    emitter.progress("depth_maps", 7, 11, 0.42, "Depth maps: 12 of 40 photos")
    clock.now += HEARTBEAT_EVERY_S - 1
    emitter.tick()
    assert len(lines(out)) == 1
    clock.now += 1
    emitter.tick()
    first, again = lines(out)
    assert first == again
    assert HEARTBEAT_EVERY_S < 30


def test_heartbeat_before_a_first_stage(setup) -> None:
    emitter, out, clock = setup
    clock.now += HEARTBEAT_EVERY_S
    emitter.tick()
    [beat] = lines(out)
    assert (beat["stage"], beat["stage_index"], beat["stage_count"], beat["fraction"]) == ("start", 1, 1, 0.0)
    models.WorkerMessage.model_validate(beat)


def test_fraction_never_goes_down(setup) -> None:
    emitter, out, clock = setup
    emitter.progress("a", 1, 2, 0.5, None)
    clock.now += 1
    emitter.progress("b", 2, 2, 0.2, None)
    clock.now += 1
    emitter.progress("b", 2, 2, 1.7, None)
    assert [m["fraction"] for m in lines(out)] == [0.5, 0.5, 1.0]


def test_nothing_after_the_last_message(setup) -> None:
    emitter, out, clock = setup
    last = models.WorkerMessageError(type="error", run_id=RUN_ID, code="internal", message="x",
                                     retryable=True, retry_on_cpu=False)
    emitter.finish(last)
    emitter.progress("a", 1, 1, 0.5, None)
    clock.now += 100
    emitter.tick()
    emitter.finish(last)
    assert len(lines(out)) == 1
    with pytest.raises(RuntimeError):
        emitter.send(last)


def test_a_bad_stage_name_fails_in_the_task(setup) -> None:
    emitter, _, _ = setup
    with pytest.raises(ValueError):
        emitter.progress("Not A Stage!", 1, 1, 0.1, None)
