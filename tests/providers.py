#!/usr/bin/env python3
"""Connections, end to end: the four formats, errors, and what leaves the Mac.

A small server on this Mac plays an online provider and records everything it receives. With
--real, llama-server's own OpenAI, Responses and Anthropic endpoints answer with a real model.
"""
import http.server, re, socketserver, sys
from drive import *

FORMATS = ["openai-completions", "openai-responses", "anthropic-messages", "google-generative-ai"]
seen, mode = [], {"m": "ok"}


def reply_for(text):
    """What a sensible model would write."""
    if "Quarterly review" in text:
        return 'select e12 "Bar"\nselect e15 "Bottom"\nclick e7\ndone\n'
    m = re.findall(r'button "Increment" (e\d+)', text)
    if "Already done" in text:
        return "done Counted\n"
    return f"click {m[-1]}\ndone Counted\n" if m else "fail no button\n"


def events(path, text):
    cut = [text[i:i + 5] for i in range(0, len(text), 5)]
    if "chat/completions" in path:
        return [{"choices": [{"delta": {"content": c}}]} for c in cut] + [{"choices": [], "usage": {"prompt_tokens": 500, "completion_tokens": 12}}]
    if path.endswith("/responses"):
        return [{"type": "response.output_text.delta", "delta": c} for c in cut] + [{"type": "response.completed", "response": {"usage": {"input_tokens": 500, "output_tokens": 12}}}]
    if path.endswith("/messages"):
        return [{"type": "message_start", "message": {"usage": {"input_tokens": 500}}}] + [{"type": "content_block_delta", "delta": {"type": "text_delta", "text": c}} for c in cut] + [{"type": "message_delta", "usage": {"output_tokens": 12}}, {"type": "message_stop"}]
    return [{"candidates": [{"content": {"parts": [{"text": c}]}}]} for c in cut] + [{"usageMetadata": {"promptTokenCount": 500, "candidatesTokenCount": 12}}]


class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def do_HEAD(self):
        seen.append(("HEAD", self.path, dict(self.headers), ""))
        self.send_response(404); self.send_header("content-length", "0"); self.end_headers()

    def do_GET(self):
        seen.append(("GET", self.path, dict(self.headers), ""))
        self.out(200, json.dumps({"data": [{"id": "good-model"}, {"id": "text-embedding-1"}]}))

    def out(self, status, body):
        self.send_response(status); self.send_header("content-type", "application/json"); self.send_header("content-length", str(len(body))); self.end_headers(); self.wfile.write(body.encode())

    def do_POST(self):
        body = self.rfile.read(int(self.headers["content-length"])).decode()
        seen.append(("POST", self.path, dict(self.headers), body))
        m = mode["m"]
        if m == "dead":
            self.close_connection = True; self.connection.close(); return
        key = self.headers.get("authorization") or self.headers.get("x-api-key") or self.headers.get("x-goog-api-key") or ""
        if m == "limit":
            return self.out(429, '{"error":{"message":"weekly limit"}}')
        if not key.endswith("sekret-123"):
            return self.out(401, '{"error":{"message":"bad key"}}')
        if m == "once" :
            mode["m"] = "ok"
            return self.out(503, "<html>busy")
        self.send_response(200); self.send_header("content-type", "text/event-stream"); self.send_header("connection", "close"); self.end_headers()
        ev = events(self.path, reply_for(body.replace('\\"', '"')))
        try:
            for i, e in enumerate(ev):
                if m == "break" and i == 3:
                    mode["m"] = "ok"
                    self.connection.close(); return
                self.wfile.write(f"data: {json.dumps(e)}\n\n".encode()); self.wfile.flush(); time.sleep(.004)
            if "chat/completions" in self.path:
                self.wfile.write(b"data: [DONE]\n\n")
        except OSError:
            pass
        self.close_connection = True


class S(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


srv = S(("127.0.0.1", 0), H)
threading.Thread(target=srv.serve_forever, daemon=True).start()
PORT = srv.server_address[1]
BASE = f"http://127.0.0.1:{PORT}/v1"
bad = []


def check(name, ok, note=""):
    print(("ok    " if ok else "FAIL  ") + name + (f"  {note}" if note and not ok else ""), flush=True)
    if not ok:
        bad.append(name)


fx = Fixture()
c = Core(env={"OPENDIVE_TARGET": "OpenDive Fixture", "OPENDIVE_TREAT_AS_ONLINE": f"127.0.0.1:{PORT}"})
c.ready(planner=False)


def connect(**k):
    c.send("connect", **k)
    return c.wait(lambda v: v["event"] == "connected", 30)


def use(model):
    c.send("settings", set={"model": model}); c.wait(lambda v: v["event"] == "status" and v["settings"]["model"] == model, 10)


r = connect(provider="", base="http://example.com/v1", key="x", api=FORMATS[0])
check("an unencrypted address is refused", not r["ok"] and "https" in r["text"], r)
r = connect(provider="bad", base=BASE, key="wrong", api=FORMATS[0])
check("a wrong key is refused and not kept", not r["ok"] and "did not accept the key" in r["text"] and "bad" not in (c.home / "providers.json").read_text(), r)

for f in FORMATS:
    seen.clear()
    r = connect(provider=f, name=f, base=BASE, key="sekret-123", api=f)
    check(f"{f}: connects and passes the speed check", r["ok"] and r["test"]["right"] and r["test"]["first_ms"] is not None, r)
    use(r["model"])
    n = fx.state["count"]; seen.clear()
    r, ev = c.run("Please make the counter go up by one")
    check(f"{f}: carries out a request", r["result"] == "done" and fx.state["count"] == n + 1, r)
    check(f"{f}: counts tokens", r["tokens"]["output"] == 12 and r["tokens"]["input"] == 500, r["tokens"])

files = "".join(p.read_text(errors="ignore") for p in c.home.rglob("*") if p.is_file())
check("the key is in no file", "sekret-123" not in files)
check("the key is in no message to the app", "sekret-123" not in json.dumps(c.log))

# What leaves the Mac, and when.
seen.clear(); c.send("open"); time.sleep(1.2); c.send("partial", text="open the"); time.sleep(.4)
check("opening the bar sends no window text", not [s for s in seen if s[0] == "POST" or s[3]], seen)
c.run("Please make the counter go up by one")
check("the window goes out after the request", any("Increment" in s[3] for s in seen))
body = "".join(s[3] for s in seen)
check("no picture is sent unless allowed", "base64" not in body)
subprocess.run([CORE, "hands", json.dumps([{"do": "use", "app": "OpenDive Fixture", "look": False}, {"do": "set", "label": "Password", "value": "hunter2secret"}])], env={**os.environ, "OPENDIVE_HOME": str(c.home)}, capture_output=True)
seen.clear(); c.run("Please make the counter go up by one")
check("a password in the window is never sent", fx.state["password"] == "hunter2secret" and "hunter2secret" not in "".join(s[3] for s in seen) and seen)
seen.clear(); c.run("click Increment")
check("a named button sends nothing", not seen, seen)

n = fx.state["count"]
c.send("settings", set={"never_send": ["app.opendive.fixture"]}); time.sleep(.3); seen.clear()
r, _ = c.run("Please make the counter go up by one")
check("a never-send app stays here", r["result"] == "failed" and "never-send" in r["text"] and not seen, r)
c.send("settings", set={"never_send": []}); time.sleep(.3)

# When things break.
mode["m"] = "once"; n = fx.state["count"]
r, _ = c.run("Please make the counter go up by one")
check("a hiccup before the first step is retried once", r["result"] == "done" and fx.state["count"] == n + 1, r)
mode["m"] = "break"; n = fx.state["count"]
r, _ = c.run("Please make the counter go up by one")
check("a connection lost mid-plan never repeats a step", r["result"] == "done" and fx.state["count"] == n + 1, (r, fx.state["count"], n))
mode["m"] = "limit"; n = len(seen)
r, _ = c.run("Please make the counter go up by one")
check("a reached limit is explained, without retries", r["result"] == "failed" and "limit" in r["text"] and len(seen) == n + 1, r)
mode["m"] = "dead"
r, _ = c.run("Please make the counter go up by one")
check("an unreachable provider is explained", r["result"] == "failed" and "reached" in r["text"], r)
c.send("disconnect", provider=FORMATS[3]); s = c.wait(lambda v: v["event"] == "status", 5)
check("disconnecting clears the choice", s["settings"]["model"] == "" and FORMATS[3] not in s["settings"]["connected"])
r, _ = c.run("Please make the counter go up by one")
check("without a model it says what to do", r["result"] == "failed" and "Choose a model" in r["text"], r)

if "--real" in sys.argv:
    model = next(pathlib.Path.home().glob("Library/Application Support/OpenDive/models/Qwen3.5-9B-Q4_K_M.gguf"))
    p = subprocess.Popen([str(ROOT / "vendor/llama/llama-server"), "-m", str(model), "--port", "18777", "--jinja", "--reasoning", "off", "-c", "16384", "-np", "1"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    import urllib.request
    for _ in range(300):
        try:
            urllib.request.urlopen("http://127.0.0.1:18777/health", timeout=1); break
        except Exception:
            time.sleep(.2)
    for f in FORMATS[:3]:
        r = connect(provider="real-" + f, base="http://127.0.0.1:18777/v1", key="any", api=f)
        ok = r["ok"]
        if ok:
            use(r["model"]); n = fx.state["count"]
            r, _ = c.run("Please press the increment button")
            ok = r["result"] == "done" and fx.state["count"] == n + 1
        check(f"real server, {f}", ok, r)
    p.kill()

c.close(); fx.close()
print("\nall passed" if not bad else f"\nfailed: {bad}")
sys.exit(bool(bad))
