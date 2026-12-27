"""Answers like Gemini and Groq, and writes down what it was asked.

usage: mock_server.py PORT DIR
DIR/mode:  ok | 401 | slow
DIR/heard: what every recording is taken to say, instead of a counting text
DIR/answer: what the AI writes when it is asked in words
DIR/tools: the tools it chooses, as a JSON list of {name, args}
DIR/asked, DIR/asked-tools: the last request in words, without and with tools
DIR/visited: pages a browser asked for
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
        body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        with open(os.path.join(out, "visited"), "a") as f:
            f.write(self.path + "\n")
        self.answer(404, "")

    def choose(self, body):
        open(os.path.join(out, "asked-tools"), "wb").write(body)
        calls = json.loads(said("tools") or "[]")
        if "chat" not in self.path:
            parts = [{"functionCall": c} for c in calls]
            return self.answer(200, json.dumps({"candidates": [{"content": {"role": "model", "parts": parts}, "finishReason": "STOP"}]}))
        # One at a time, telling what is left
        c, rest = calls[0], calls[1:]
        json.dump(rest, open(os.path.join(out, "tools"), "w"))
        args = {**c["args"], **({"still_to_do": "残りもして"} if rest else {})}
        call = {"id": "1", "type": "function", "function": {"name": c["name"], "arguments": json.dumps(args)}}
        self.answer(200, json.dumps({"choices": [{"index": 0, "finish_reason": "tool_calls", "message": {"role": "assistant", "tool_calls": [call]}}]}))

    def do_POST(self):
        global count
        body = self.rfile.read(int(self.headers["Content-Length"]))
        now = int(time.time() * 1000)
        mode = open(os.path.join(out, "mode")).read().strip()
        seconds = level = 0
        wav = None
        if "generateContent" in self.path:
            parts = json.loads(body)["contents"][0]["parts"]
            data = next((p.get("inline_data") or p.get("inlineData") for p in parts if "text" not in p), None)
            if data:
                wav = base64.b64decode(data["data"].replace("-", "+").replace("_", "/"))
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
            time.sleep(3)
        if not wav and json.loads(body).get("tools"):
            return self.choose(body)
        count += 1
        text = f"貼り付けテスト{count}番。"
        if wav:
            text = said("heard") or text
        elif "chat" not in self.path or said("answer"):
            text = said("answer")
            open(os.path.join(out, "asked"), "wb").write(body)
        if "transcriptions" in self.path:
            return self.answer(200, said("heard") or "えーっと貼り付けテスト", "text/plain")
        if "chat" in self.path:
            return self.answer(200, json.dumps({"id": "x", "object": "chat.completion", "created": 1, "model": "m", "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": text}}]}))
        self.answer(200, json.dumps({"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}, "finishReason": "STOP"}]}))


class Server(ThreadingHTTPServer):
    def server_bind(self):
        # The usual one looks up this machine's name, which can take a minute.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "localhost", port


Server(("127.0.0.1", port), H).serve_forever()
