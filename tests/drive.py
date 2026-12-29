"""Drives the real core over its real protocol, for the end-to-end suites."""
import json, os, pathlib, queue, subprocess, tempfile, threading, time

ROOT = pathlib.Path(__file__).resolve().parent.parent
CORE = os.environ.get("OPENDIVE_CORE") or str(ROOT / "target/release/opendive-core")
FIXTURE = ROOT / "target/fixture/OpenDive Fixture.app/Contents/MacOS/Fixture"


class Fixture:
    """The test app; `state` is what it really received."""

    def __init__(self, *args):
        self.path = pathlib.Path(tempfile.mkdtemp(prefix="opendive-fx-")) / "state.json"
        self.proc = subprocess.Popen([str(FIXTURE), "--state", str(self.path), *args], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            if self.path.exists():
                break
            time.sleep(0.05)
        time.sleep(0.4)

    @property
    def state(self):
        for _ in range(20):
            try:
                return json.loads(self.path.read_text())
            except Exception:
                time.sleep(0.02)
        return {}

    def until(self, ok, seconds=3):
        t = time.time()
        while time.time() - t < seconds:
            if ok(self.state):
                return True
            time.sleep(0.05)
        return False

    def close(self):
        self.proc.kill()
        self.proc.wait()


class Core:
    def __init__(self, home=None, env=None, model=None, settings=None):
        self.home = pathlib.Path(home or tempfile.mkdtemp(prefix="opendive-home-"))
        s = dict(settings or {})
        if model:
            s["model"] = model
        if s:
            (self.home / "settings.json").write_text(json.dumps(s))
        e = {**os.environ, "OPENDIVE_HOME": str(self.home), "OPENDIVE_NO_KEYCHAIN": "1", **(env or {})}
        self.proc = subprocess.Popen([CORE, "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(self.home / "stderr.log", "w"), env=e, text=True, bufsize=1)
        self.q, self.log, self.ids = queue.Queue(), [], 0
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            v = json.loads(line)
            v["_t"] = time.time()
            self.log.append(v)
            self.q.put(v)

    def send(self, do, **k):
        self.proc.stdin.write(json.dumps({"do": do, **k}) + "\n")
        self.proc.stdin.flush()

    def wait(self, ok, seconds=30):
        end = time.time() + seconds
        while time.time() < end:
            try:
                v = self.q.get(timeout=max(0.01, end - time.time()))
            except queue.Empty:
                break
            if ok(v):
                return v
        raise TimeoutError("no matching event; last: " + json.dumps(self.log[-5:], default=str)[:1500])

    def ready(self, planner=True, seconds=240):
        want = {"decision"} | ({"planner"} if planner else set())
        while want:
            v = self.wait(lambda v: v["event"] == "model" and v["state"] in ("ready", "failed"), seconds)
            assert v["state"] == "ready", v
            want.discard(v["which"])

    def start(self, text):
        self.ids += 1
        self.send("request", id=self.ids, text=text)
        return self.ids

    def run(self, text, on=None, seconds=90):
        """Sends a request and returns (result, events). `on(event)` may answer questions."""
        t0 = time.time()
        i = self.start(text)
        ev = []
        while True:
            v = self.wait(lambda v: v.get("id", i) == i, seconds)
            ev.append(v)
            if v["event"] == "result":
                v["wall_ms"] = int((v["_t"] - t0) * 1000)
                return v, ev
            if on:
                on(v)
            elif v["event"] in ("confirm",):
                self.send("decline")
            elif v["event"] == "handover":
                self.send("stop")

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(10)
        except Exception:
            self.proc.kill()


def steps(ev):
    return [e["label"] for e in ev if e["event"] == "step" and e["status"] == "done"]
