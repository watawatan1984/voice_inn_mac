"""Answers like Gemini and Groq, and writes down what it was asked.

usage: mock_server.py PORT DIR
DIR/mode:  ok | 401 | slow
DIR/log:   one line per request: time in ms, path, seconds of audio, its level
"""
import array, base64, json, math, os, socketserver, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port, out = int(sys.argv[1]), sys.argv[2]
count = 0


def audio(wav):
    at = wav.find(b"data")
    rate = int.from_bytes(wav[24:28], "little")
    channels = int.from_bytes(wav[22:24], "little")
    body = wav[at + 8 :]
    pcm = array.array("h", body[: len(body) // 2 * 2])
    level = math.sqrt(sum(s * s for s in pcm) / max(1, len(pcm))) / 32768
    return len(pcm) / rate / channels, level


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, status, body, kind="application/json"):
        body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.answer(404, "")

    def do_POST(self):
        global count
        body = self.rfile.read(int(self.headers["Content-Length"]))
        now = int(time.time() * 1000)
        mode = open(os.path.join(out, "mode")).read().strip()
        seconds = level = 0
        wav = None
        if "generateContent" in self.path:
            parts = json.loads(body)["contents"][0]["parts"]
            data = next(p.get("inline_data") or p.get("inlineData") for p in parts if "text" not in p)["data"]
            wav = base64.b64decode(data.replace("-", "+").replace("_", "/"))
        elif "transcriptions" in self.path:
            wav = body[body.find(b"RIFF") :]
            wav = wav[: wav.rfind(b"\r\n--")]
        if wav:
            seconds, level = audio(wav)
            open(os.path.join(out, "last.wav"), "wb").write(wav)
        with open(os.path.join(out, "log"), "a") as f:
            f.write(f"{now} {self.path} {seconds:.2f} {level:.4f} {len(body)}\n")
        if mode == "401":
            return self.answer(401, json.dumps({"error": {"message": "bad key", "code": 401, "status": "UNAUTHENTICATED"}}))
        if mode == "slow":
            time.sleep(1.5)
        count += 1
        text = f"貼り付けテスト{count}番。"
        if "transcriptions" in self.path:
            return self.answer(200, "えーっと貼り付けテスト", "text/plain")
        if "chat" in self.path:
            return self.answer(200, json.dumps({"id": "x", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": text}}]}))
        self.answer(200, json.dumps({"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}, "finishReason": "STOP"}]}))


class Server(ThreadingHTTPServer):
    def server_bind(self):
        # The usual one looks up this machine's name, which can take a minute.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "localhost", port


Server(("127.0.0.1", port), H).serve_forever()
