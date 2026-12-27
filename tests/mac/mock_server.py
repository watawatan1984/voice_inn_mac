"""Answers like Groq, Gemini, OpenRouter and NVIDIA, and writes down what it was
asked. Written after their documentation; the real services were not used.

usage: mock_server.py PORT DIR
DIR/mode:  ok | 401 (everybody) | polish-500, polish-404 (only who polishes)
           | slow (only the first step) | no-tools (the model knows none)
DIR/heard: what every recording is taken to say
DIR/answer: what the AI writes when it is asked in words, instead of a counting text
DIR/tools: the tools it chooses, as a JSON list of {name, args}
DIR/asked, DIR/asked-tools: the last request in words, without and with tools
DIR/visited: pages a browser asked for
DIR/log:   one line per request: time in ms, path, seconds of audio, its level, bytes
"""
import array, base64, json, math, os, socketserver, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, out = int(sys.argv[1]), sys.argv[2]
count = 0
# Whose key belongs where. "test" is what older versions are started with.
KEYS = {"/openai/": "groq", "/v1beta/": "gemini", "/api/v1/": "openrouter", "/nvidia/": "nvidia"}


def audio(wav):
    at = wav.find(b"data")
    rate = int.from_bytes(wav[24:28], "little")
    channels = int.from_bytes(wav[22:24], "little")
    body = wav[at + 8 :]
    pcm = array.array("h", body[: len(body) // 2 * 2])
    level = math.sqrt(sum(s * s for s in pcm) / max(1, len(pcm))) / 32768
    return len(pcm) / rate / channels, level


def said(name):
    try:
        return open(os.path.join(out, name), encoding="utf-8").read()
    except FileNotFoundError:
        return ""


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, status, body, kind="application/json"):
        if not isinstance(body, str):
            body = json.dumps(body)
        body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def fail(self, status, message):
        self.answer(status, {"error": {"message": message, "code": status, "status": "X"}})

    def do_GET(self):
        with open(os.path.join(out, "visited"), "a") as f:
            f.write(self.path + "\n")
        self.answer(404, "")

    def key_is_right(self):
        sent = self.headers.get("x-goog-api-key") or (self.headers.get("Authorization") or "").replace("Bearer ", "")
        owner = next((v for k, v in KEYS.items() if self.path.startswith(k)), None)
        return sent in ("test", f"test-{owner}")

    def choose(self, body):
        open(os.path.join(out, "asked-tools"), "wb").write(body)
        calls = json.loads(said("tools") or "[]")
        if "chat" not in self.path:
            parts = [{"functionCall": c} for c in calls]
            return self.answer(200, {"candidates": [{"content": {"role": "model", "parts": parts}, "finishReason": "STOP"}]})
        # One at a time, telling what is left
        c, rest = calls[0], calls[1:]
        # The last one is chosen again by every later request
        json.dump(rest or calls, open(os.path.join(out, "tools"), "w"))
        args = {**c["args"], **({"still_to_do": "残りもして"} if rest else {})}
        call = {"id": "1", "type": "function", "function": {"name": c["name"], "arguments": json.dumps(args)}}
        self.answer(200, {"choices": [{"index": 0, "finish_reason": "tool_calls", "message": {"role": "assistant", "tool_calls": [call]}}]})

    def do_POST(self):
        global count
        body = self.rfile.read(int(self.headers["Content-Length"]))
        now = int(time.time() * 1000)
        mode = open(os.path.join(out, "mode")).read().strip()
        seconds = level = 0
        wav = None
        if "transcriptions" in self.path:
            wav = body[body.find(b"RIFF") :]
            wav = wav[: wav.rfind(b"\r\n--")]
        elif "generateContent" in self.path:
            # Versions before the split sent the audio here
            parts = json.loads(body)["contents"][0]["parts"]
            data = next((p.get("inline_data") or p.get("inlineData") for p in parts if "text" not in p), None)
            if data:
                wav = base64.b64decode(data["data"].replace("-", "+").replace("_", "/"))
        if wav:
            seconds, level = audio(wav)
            open(os.path.join(out, "last.wav"), "wb").write(wav)
        with open(os.path.join(out, "log"), "a") as f:
            f.write(f"{now} {self.path} {seconds:.2f} {level:.4f} {len(body)}\n")
        if mode == "401" or not self.key_is_right():
            return self.fail(401, "bad key")
        if mode == "slow" and wav:
            time.sleep(3)
        if mode.startswith("polish-") and not wav:
            return self.fail(int(mode[7:]), "it does not work today")
        if not wav and json.loads(body).get("tools"):
            if mode == "no-tools":
                return self.fail(404, "No endpoints found that support tool use")
            return self.choose(body)
        if "transcriptions" in self.path:
            return self.answer(200, said("heard") or "えーっと貼り付けテスト", "text/plain")
        count += 1
        text = said("heard" if wav else "answer") or f"貼り付けテスト{count}番。"
        if not wav:
            open(os.path.join(out, "asked"), "wb").write(body)
        if "chat" in self.path:
            return self.answer(200, {"id": "x", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": text}}]})
        self.answer(200, {"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}, "finishReason": "STOP"}]})


class Server(ThreadingHTTPServer):
    def server_bind(self):
        # The usual one looks up this machine's name, which can take a minute.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "localhost", port


Server(("127.0.0.1", port), H).serve_forever()
