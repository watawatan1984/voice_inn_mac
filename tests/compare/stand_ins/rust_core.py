"""Stands in for the original's recorder module.

The original one is built with maturin and PyO3, which are not among the
packages of its requirements.txt. This has the same interface on top of
sounddevice, which is.
"""

import array
import math
import wave

import sounddevice


def get_input_devices():
    return [(i, d["name"]) for i, d in enumerate(sounddevice.query_devices()) if d["max_input_channels"]]


class PyAudioRecorder:
    def __init__(self):
        self.stream = self.file = None
        self.peak = self.squares = 0.0
        self.samples = 0

    def start(self, path, device=None):
        info = sounddevice.query_devices(device, "input")
        rate = int(info["default_samplerate"])
        self.peak = self.squares = 0.0
        self.samples = 0
        self.file = wave.open(path, "wb")
        self.file.setnchannels(1)
        self.file.setsampwidth(2)
        self.file.setframerate(rate)
        self.stream = sounddevice.RawInputStream(rate, device=device, channels=1, dtype="int16", callback=self._data)
        self.stream.start()
        return rate

    def _data(self, data, frames, _time, _status):
        block = array.array("h", bytes(data))
        self.file.writeframesraw(block)
        self.peak = max(self.peak, max(map(abs, block)) / 32768)
        self.squares += sum(s * s for s in block) / 32768**2
        self.samples += len(block)

    def stop(self):
        if self.stream:
            self.stream.stop()
            self.stream.close()
            self.file.close()
            self.stream = None

    def get_stats(self):
        return self.peak, math.sqrt(self.squares / max(1, self.samples)), self.samples

    def is_silence(self, energy, peak, _min_seconds):
        return self.get_stats()[1] < energy and self.peak < peak
