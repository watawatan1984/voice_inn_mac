"""Stands in for pynput, which on a Mac needs PyObjC, and that is not among the
packages of the original's requirements.txt. Reads "down" and "up" from the
pipe named in KEY_PIPE instead of watching the keyboard."""

import contextlib
import os
import threading
import types


class Key:
    alt_l, alt_r, ctrl_l, ctrl_r, ctrl = "alt_l", "alt_r", "ctrl_l", "ctrl_r", "ctrl"


class Listener(threading.Thread):
    def __init__(self, on_press, on_release):
        super().__init__(daemon=True)
        self.on_press, self.on_release = on_press, on_release

    def run(self):
        while True:
            with open(os.environ["KEY_PIPE"]) as pipe:
                for line in pipe:
                    (self.on_press if line.strip() == "down" else self.on_release)(Key.alt_l)

    def stop(self):
        pass


class Controller:
    def press(self, _):
        pass

    release = press

    @contextlib.contextmanager
    def pressed(self, _):
        yield


keyboard = types.SimpleNamespace(Key=Key, Listener=Listener, Controller=Controller)
