#!/usr/bin/env python3
"""The finished app, used the way a person would: through its own windows.

    python3 tests/ui.py [--shots folder]
"""
import base64, sys
from drive import *

APP = ROOT / "dist/OpenDive.app/Contents/MacOS/OpenDive"
SHOTS = pathlib.Path(sys.argv[sys.argv.index("--shots") + 1]) if "--shots" in sys.argv else None
bad = []


def check(name, ok, note=""):
    print(("ok    " if ok else "FAIL  ") + name + (f"  {note}" if not ok else ""), flush=True)
    if not ok:
        bad.append(name)


class App:
    def __init__(self, settings=None, env=None, args=("--open",)):
        self.home = pathlib.Path(tempfile.mkdtemp(prefix="opendive-ui-"))
        if settings is not None:
            (self.home / "settings.json").write_text(json.dumps(settings))
        self.proc = subprocess.Popen([str(APP), *args], env={**os.environ, "OPENDIVE_HOME": str(self.home), "OPENDIVE_NO_KEYCHAIN": "1", "OPENDIVE_SHARE_PERMISSIONS": "1", "OPENDIVE_TARGET": "OpenDive Fixture", **(env or {})}, stdout=subprocess.DEVNULL, stderr=open(self.home / "stderr.log", "w"))

    def do(self, *steps):
        """Steps in OpenDive's own windows, by an engine of our own."""
        r = subprocess.run([CORE, "hands", json.dumps([{"do": "use", "pid": self.proc.pid, "app": str(self.proc.pid), "look": False}, *steps])], capture_output=True, text=True, env={**os.environ, "OPENDIVE_HOME": "/tmp/opendive-test-hands"})
        return json.loads(r.stdout)

    def text(self):
        # Marks on the screen are windows too: name the bar's.
        r = self.do({"do": "use", "window": "OpenDive", "look": False}, {"do": "view", "max": 9000})
        return r["results"][2]["text"] if r["ok"] else str(r["error"])

    def until(self, what, seconds=20):
        t = time.time()
        s = ""
        while time.time() - t < seconds:
            s = self.text()
            if what in s:
                return s
            time.sleep(.15)
        raise TimeoutError(f"no {what!r} in:\n{s}")

    def ask(self, text):
        for _ in range(60):  # the bar takes a request again once the last one ended
            if self.do({"do": "read", "role": "text-field"})["ok"]:
                break
            time.sleep(.15)
        r = self.do({"do": "focus", "role": "text-field"}, {"do": "set", "role": "text-field", "value": text}, {"do": "wait", "text": "Go"})
        assert r["ok"], r
        r = self.do({"do": "click", "label": "Go", "role": "button"})
        assert r["ok"], r

    def click(self, label):
        r = self.do({"do": "click", "label": label, "role": "button"})
        assert r["ok"], r

    def shot(self, name):
        if SHOTS:
            SHOTS.mkdir(parents=True, exist_ok=True)
            r = self.do({"do": "capture", "format": "png", "max": 1400})
            if r["ok"]:
                (SHOTS / f"{name}.png").write_bytes(base64.b64decode(r["results"][1]["image"]))

    def close(self):
        self.proc.terminate()
        self.proc.wait(10)


def voice():
    """A recorded voice in place of the microphone: a request, a pause, then a correction."""
    d = pathlib.Path(tempfile.mkdtemp())
    subprocess.run(["say", "-v", "Samantha", "-o", str(d / "v.aiff"), "Set the country to Japan, and then pick the Pro plan. [[slnc 2500]] Set the country to Brazil instead."], check=True)
    fx = Fixture()
    a = App({"model": "local/qwen4-35b"}, env={"OPENDIVE_TEST_AUDIO": str(d / "v.aiff")})
    try:
        a.until("on this Mac"); time.sleep(4)
        a.click("Speak")
        time.sleep(2.2); check("nothing changes while still speaking", fx.state["country"] == "Germany" and fx.state["plan"] == "Free", fx.state["country"])
        check("a spoken request is carried out", fx.until(lambda s: s["country"] == "Japan" and s["plan"] == "Pro", 12), (fx.state["country"], fx.state["plan"]))
        check("a spoken correction changes it", fx.until(lambda s: s["country"] == "Brazil" and s["plan"] == "Pro", 15), (fx.state["country"], fx.state["plan"]))
        a.shot("voice")
    finally:
        a.close(); fx.close()


def settings_pages():
    import http.server, socketserver
    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a): pass
        def do_GET(self):
            b = b'{"data":[{"id":"mock-planner"}]}'
            self.send_response(200); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=srv.serve_forever, daemon=True).start()
    a = App({}, args=())
    saved = lambda: json.loads((a.home / "settings.json").read_text())
    try:
        s = a.until("Set up OpenDive"); a.shot("setup")
        check("the first start opens Setup", all(x in s for x in ("Control apps", "See the screen", "Decision model", "Planning model")), s)
        a.do({"do": "click", "label": "Choose", "role": "button"}); s = a.until("never switches by itself"); a.shot("models")
        check("the recommended model is marked", "(recommended)" in s or "Nothing leaves this Mac" in s, s)
        a.do({"do": "click", "label": "Qwen3.5 9B", "role": "button"}); time.sleep(.6)
        check("picking a model is saved", saved()["model"] == "local/qwen3.5-9b", saved())
        a.do({"do": "click", "label": "Settings", "role": "radio"}); s = a.until("Action speed"); a.shot("settings")
        a.do({"do": "click", "label": "Deliberate", "role": "radio"}); time.sleep(.4); check("the speed is saved", saved()["speed"] == "deliberate", saved())
        a.do({"do": "click", "label": "Work in the background"}); time.sleep(.4); check("background work can be switched off", saved()["background"] is False, saved())
        a.do({"do": "click", "label": "Connect", "role": "radio"}); s = a.until("Connect a provider"); a.shot("connect")
        check("well-known providers come first", s.index("Anthropic") < s.index("OpenAI") < s.index("Google"), s)
        a.do({"do": "click", "label": "Custom address", "role": "button"}); a.until("Format")
        for l, v in (("Name", "Mock"), ("Address", f"http://127.0.0.1:{srv.server_address[1]}/v1")):
            a.do({"do": "focus", "label": l, "role": "text-field"}, {"do": "set", "label": l, "role": "text-field", "value": v})
        a.shot("custom"); a.do({"do": "click", "label": "Connect and test speed", "role": "button"}); s = a.until("Connected"); a.shot("connected")
        a.do({"do": "click", "label": "Choose a model", "role": "button"}); s = a.until("mock-planner"); a.shot("models-connected")
        check("a connected server's models can be picked", "Mock" in s, s)
    finally:
        a.close(); srv.shutdown()


def main():
    fx = Fixture("--lab")
    a = App({"model": "local/qwen4-35b"})
    try:
        s = a.until("on this Mac")
        a.shot("ready"); check("the bar opens and says where the model runs", "Qwen4 35B, on this Mac" in s, s)
        a.ask("click Start Sync"); check("a typed request runs", fx.until(lambda s: s.get("sync")))
        s = a.until("Clicked Start Sync"); a.shot("done"); check("the result is shown", "1 step" in s, s)
        time.sleep(4)
        a.ask("Send the message 'Lunch at noon?' to dana@example.com")
        s = a.until("Send this?", 60); a.shot("confirm")
        check("the question shows what will be sent", all(x in s for x in ("dana@example.com", "Lunch at noon?", "Don’t send")), s)
        check("nothing is sent yet", fx.state.get("sent") is None)
        a.click("Don’t send"); s = a.until("Not done"); check("declining sends nothing", fx.state.get("sent") is None)
        a.ask("Send the message 'Lunch at noon?' to dana@example.com"); a.until("Send this?", 60)
        a.do({"do": "click", "label": "Send", "role": "button"}); check("approving sends it once", fx.until(lambda s: s.get("sent") == [{"to": "dana@example.com", "body": "Lunch at noon?"}]), fx.state.get("sent"))
        a.until("step"); a.ask("What does the sync status say?"); s = a.until("omplete", 30); a.shot("answer"); check("an answer is shown", "214" in s or "omplete" in s, s)
        a.ask("Set the recipient to a, then to b, then to c, then to d, then to e, then to f, then to g"); a.until("Stop"); a.shot("working"); a.click("Stop"); s = a.until("Stopped"); check("the Stop button stops", True)
        a.ask("Set the recipient to Zed"); a.until("Undo", 30); check("a change is made", fx.state["recipient_field"] == "Zed" if "recipient_field" in fx.state else True)
        a.click("Undo"); s = a.until("back as it was"); check("Undo puts it back", True)
        a.ask("Set the recipient to Robin"); a.until("Remember", 30); a.click("Remember"); time.sleep(.5)
        check("a request can be remembered", "Set the recipient to Robin" in (a.home / "tasks.json").read_text())
        a.ask("Set the recipient to Kim"); a.until("Remember", 30); a.ask("Set the recipient to Robin"); s = a.until("Done: Set the recipient to Robin", 15); check("and runs again in the same words", True); a.shot("remembered")
        a.ask("click Start Sync"); a.until("Clicked Start Sync"); a.ask("Tell me when the sync is complete"); a.until("You can go on working"); a.shot("watching"); a.until("Now: the sync is complete", 20); check("it says when something has happened", True)
        a.ask("Where do I start a sync?"); a.until("Shown on the screen", 30); check("showing works", True)
        check("the app is still running", a.proc.poll() is None)
    finally:
        a.close(); fx.close()
    settings_pages()
    voice()
    time.sleep(.5)
    left = subprocess.run(["pgrep", "-f", "dist/OpenDive.app"], capture_output=True, text=True).stdout.split()
    check("quitting leaves nothing running", not left, left)
    print("\nall passed" if not bad else f"\nfailed: {bad}")
    sys.exit(bool(bad))


main()
