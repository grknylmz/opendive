#!/usr/bin/env python3
"""How long each path takes, from the request to the first and the last action, in the test app.

    python3 bench/speed.py [--n 50] [--model local/qwen4-35b] [--out bench/results/speed.json]
    python3 bench/speed.py --check      the release rule: no path more than 10% slower than the saved run
"""
import argparse, statistics, sys
sys.path.insert(0, str(__import__("pathlib").Path(__file__).resolve().parent.parent / "tests"))
from drive import *

ap = argparse.ArgumentParser(); ap.add_argument("--n", type=int, default=50); ap.add_argument("--model", default="local/qwen4-35b"); ap.add_argument("--out"); ap.add_argument("--check", action="store_true", help="fail when a path is over 10%% slower than bench/results/speed.json"); ap.add_argument("--pause", type=float, default=1.0, help="seconds between opening the bar and the request")
a = ap.parse_args()
fx = Fixture(); c = Core(model=a.model); (c.home / "target").write_text("OpenDive Fixture")
rows = {}


def q(v, p):
    v = sorted(v); return round(v[min(len(v) - 1, int(len(v) * p))])


def path(name, text, ok):
    first, whole, seen, good = [], [], [], 0
    for i in range(a.n):
        c.send("forget"); c.send("open"); time.sleep(a.pause)
        t = text(i) if callable(text) else text
        t0 = time.time(); r, _ = c.run(t); at = fx.state.get("last_event_at") or 0
        if at > t0:  # when the app itself noticed
            seen.append((at - t0) * 1000)
        good += bool(ok(r, i))
        if r["first_action_ms"]:
            first.append(r["first_action_ms"])
        whole.append(r["ms"])
    rows[name] = {"n": a.n, "right": good, "first_action_ms": {"median": q(first, .5), "p95": q(first, .95)}, "finished_ms": {"median": q(whole, .5), "p95": q(whole, .95)}, **({"app_received_ms": {"median": q(seen, .5), "p95": q(seen, .95)}} if name == "direct" and seen else {})}
    print(f"{name:24} right {good}/{a.n}  first action {rows[name]['first_action_ms']}  finished {rows[name]['finished_ms']}  {('app received it ' + str(rows[name]['app_received_ms'])) if 'app_received_ms' in rows[name] else ''}  by tens {[q(whole[k:k+10], .5) for k in range(0, len(whole), 10)]}", flush=True)


try:
    c.ready()
    path("reflex", lambda i: "scroll down" if i % 2 == 0 else "scroll up", lambda r, i: r["result"] == "done")
    path("direct", "press Increment", lambda r, i: fx.until(lambda s: s["count"] == i + 1, 1))
    C = ["Japan", "Brazil"]
    path("planned, one step", lambda i: f"The recipient lives in {C[i % 2]}, so set the country to match", lambda r, i: fx.until(lambda s: s["country"] == C[i % 2], 1))
    path("planned, three steps", lambda i: f"Set the name to Kim {i}, the country to {C[i % 2]} and write hello {i} in the notes", lambda r, i: fx.until(lambda s: s["name"] == f"Kim {i}" and s["country"] == C[i % 2] and f"hello {i}" in s["notes"], 1))
    stop = []
    for i in range(a.n):
        c.start("Click Increment ten times, one after the other"); time.sleep(.05 + (i % 10) * .12); t = time.time(); c.send("stop")
        v = c.wait(lambda v: v["event"] == "result", 5); stop.append((v["_t"] - t) * 1000) if v["result"] == "stopped" else None
    rows["stop"] = {"n": a.n, "median": q(stop, .5), "p95": q(stop, .95)}; print("stop, until all is ended", rows["stop"])
finally:
    c.close(); fx.close()
if a.out:
    pathlib.Path(a.out).write_text(json.dumps({"model": a.model, "pause": a.pause, "paths": rows}, indent=1))
if a.check:
    old = json.loads((ROOT / "bench/results/speed.json").read_text())["paths"]
    mid = lambda p: p["median"] if "median" in p else p["finished_ms"]["median"]
    # Below 5 ms of difference it is only noise.
    slow = [f"{k}: {mid(old[k])} -> {mid(v)} ms" for k, v in rows.items() if k in old and mid(v) > mid(old[k]) * 1.1 + 5]
    wrong = [k for k, v in rows.items() if v.get("right", a.n) != a.n]
    print("slower:", slow or "none", " wrong:", wrong or "none")
    sys.exit(bool(slow or wrong))
