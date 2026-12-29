#!/usr/bin/env python3
"""30 tasks in real Mac apps. Success is checked in files, a web page's own reports or the app's
window, never by asking the model.

    python3 bench/run.py [--model local/qwen4-35b] [--only T3,T7] [--out bench/results/name.json]

Only throwaway files, a local web page and a separate Chrome profile are used. Apps that were not
running before are closed afterwards.
"""
import argparse, http.server, os, shutil, signal, statistics, sys, urllib.parse
sys.path.insert(0, str(__import__("pathlib").Path(__file__).resolve().parent.parent / "tests"))
from drive import *

ap = argparse.ArgumentParser()
ap.add_argument("--model", default="local/qwen4-35b"); ap.add_argument("--only"); ap.add_argument("--out"); ap.add_argument("--debug", action="store_true"); ap.add_argument("--no-decision", action="store_true")
args = ap.parse_args()
W = pathlib.Path(tempfile.mkdtemp(prefix="opendive-bench-", dir=pathlib.Path.home() / "Library/Caches")).resolve()
HANDS = {**os.environ, "OPENDIVE_HOME": str(W / "hands")}


def hands(target, *steps):
    r = subprocess.run([CORE, "hands", json.dumps([{"do": "use", "app": str(target), "look": False}, *steps])], capture_output=True, text=True, env=HANDS)
    return json.loads(r.stdout)


def window(target):
    r = hands(target, {"do": "view", "max": 9000})
    return r["results"][1] if r["ok"] else {"text": str(r.get("error")), "title": "", "controls": []}


def pid_of(app):
    for l in subprocess.check_output(["ps", "-axo", "pid=,comm="], text=True).splitlines():
        if l.strip().endswith(f"/{app}.app/Contents/MacOS/{app}"):
            return int(l.split()[0])


# ---------- a web page that reports what happens on it ----------
PAGE = """<!doctype html><title>Tool rental</title><body style="font:16px system-ui;margin:30px"><h1>Tool rental</h1>
<nav><a href="/">Home</a> <a href="/prices">Prices</a> <a href="/contact">Contact</a></nav>
%s<script>addEventListener('input',r);addEventListener('change',r);function r(e){let t=e.target;fetch('/r',{method:'POST',body:JSON.stringify({k:t.id,v:t.type=='checkbox'?t.checked:t.value})})}
function hit(k){fetch('/r',{method:'POST',body:JSON.stringify({k:k,v:true})})}</script>"""
HOME = PAGE % """<p><label>Name <input id=name></label> <label>Days <input id=days type=number></label></p>
<p><label>Tool <select id=tool><option>Drill<option>Excavator<option>Ladder</select></label> <label><input type=checkbox id=ins> Add insurance</label></p>
<p><label>Remarks <textarea id=remarks></textarea></label></p><p><button onclick="hit('quote');out.textContent='Your quote: 84 euro'">Get quote</button> <span id=out role=status></span></p>"""
PRICES = PAGE % "<table><tr><th>Tool<th>Price per day<tr><td>Drill<td>12 euro<tr><td>Excavator<td>240 euro<tr><td>Ladder<td>9 euro</table>"
CONTACT = PAGE % "<p>Phone: 020 555 0199</p>"
web = {}


class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        web["path"] = self.path
        b = {"/": HOME, "/prices": PRICES, "/contact": CONTACT}.get(self.path, "").encode()
        self.send_response(200 if b else 404); self.send_header("content-type", "text/html"); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        v = json.loads(self.rfile.read(int(self.headers["content-length"]))); web[v["k"]] = v["v"]
        self.send_response(204); self.end_headers()


srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); threading.Thread(target=srv.serve_forever, daemon=True).start()
URL = f"http://127.0.0.1:{srv.server_address[1]}"

# ---------- setting the scene ----------
files = W / "Files"


def shows(target, title, seconds=6):
    """Waits until the scene is really there; a run never starts on some other window."""
    t = time.time()
    while time.time() - t < seconds:
        if window(target)["title"] == title:
            return True
        # It is open behind another window of the app: bring that one forward within the app.
        hands(target, {"do": "use", "window": title, "look": False}, {"do": "set", "role": "window", "attribute": "AXMain", "value": True})
        time.sleep(.2)
    return False


def close_files():
    for _ in range(4):
        if window("Finder")["title"] != "Files":
            break
        hands("Finder", {"do": "close"}); time.sleep(.3)


def finder():
    close_files()
    shutil.rmtree(files, ignore_errors=True); files.mkdir()
    for n in ("invoice.txt", "photo.txt", "notes.txt"):
        (files / n).write_text(n)
    for _ in range(3):
        subprocess.run(["open", "-g", str(files)]); time.sleep(1.2)
        if shows("Finder", "Files"):
            return "Finder"
    raise RuntimeError("the Finder window did not open")


def textedit(text="The quick brown fox.\nSecond line.\n"):
    p = W / "Letter.txt"; p.write_text(text)
    for _ in range(3):
        subprocess.run(["open", "-g", "-a", "TextEdit", str(p)]); time.sleep(1.5)
        if shows("TextEdit", "Letter.txt"):
            return "TextEdit"
    raise RuntimeError("TextEdit did not open the letter")


def app(name, wait=1.5):
    def f():
        subprocess.run(["open", "-g", "-a", name]); time.sleep(wait)
        return name
    return f


def safari(path="/"):
    def f():
        web.clear(); subprocess.run(["open", "-g", "-a", "Safari", URL + path]); time.sleep(2)
        return "Safari"
    return f


chrome_proc = None


def chrome():
    global chrome_proc
    web.clear()
    if chrome_proc is None:
        chrome_proc = subprocess.Popen(["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", f"--user-data-dir={W / 'chrome'}", "--no-first-run", "--no-default-browser-check", "--disable-sync", "--force-renderer-accessibility", f"--app={URL}/"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); time.sleep(4)
    else:
        hands(chrome_proc.pid, {"do": "key", "keys": "cmd+r"}); time.sleep(1.5)
    return chrome_proc.pid


def dictionary():
    subprocess.run(["open", "-g", "-a", "Dictionary"]); time.sleep(1.5)
    # A run before may have left another dictionary selected; the app remembers it.
    en = next((c for c in window("Dictionary")["controls"] if c["label"] == "English"), None)
    if en and not en.get("checked"):
        hands("Dictionary", {"do": "click", "label": "English", "role": "switch"})
    hands("Dictionary", {"do": "set", "role": "search-field", "value": "apple"}); time.sleep(.8)
    return "Dictionary"


letter = lambda: (W / "Letter.txt").read_text()
doc = lambda: next((c["value"] or "" for c in window("TextEdit")["controls"] if c["role"] == "text-area"), "")
settings_title = lambda: window("System Settings")["title"]
said = lambda ev: " ".join(e["text"] for e in ev if e["event"] == "answer")
calc = lambda: window("Calculator")["text"].replace("‎", "").replace(".", "").replace(",", "")

T = [
    ("T1", textedit, "Add a line at the end that says: Kind regards, Sam", lambda e: doc().rstrip().endswith("Kind regards, Sam") and "quick brown" in doc()),
    ("T2", textedit, "Replace the whole text with: Hello world", lambda e: doc().strip() == "Hello world"),
    ("T3", textedit, "Add the word Draft as a new first line and save the file", lambda e: letter().startswith("Draft\n") and "quick brown" in letter()),
    ("T4", textedit, "How many lines does this document have?", lambda e: "2" in said(e) or "two" in said(e).lower()),
    ("T5", textedit, "Fix the spelling mistakes", lambda e: "receive" in doc() and "tomorrow" in doc() and "recieve" not in doc() and "recieve" in letter(), "We recieve the goods tommorow.\n"),
    ("T6", textedit, "Make the text upper case using the Edit menu's Transformations", lambda e: "THE QUICK BROWN FOX." in doc()),
    ("T7", finder, "Create a new folder", lambda e: any(p.is_dir() for p in files.iterdir())),
    ("T8", finder, "Rename invoice.txt to invoice-2026.txt", lambda e: (files / "invoice-2026.txt").exists() and not (files / "invoice.txt").exists()),
    ("T9", finder, "Duplicate notes.txt", lambda e: len([p for p in files.iterdir() if p.name.startswith("notes")]) == 2),
    ("T10", finder, "Which files are in this folder?", lambda e: all(x in said(e) for x in ("invoice", "photo", "notes"))),
    ("T11", finder, "Switch to the list view", lambda e: any(c["role"] in ("outline", "row") for c in window("Finder")["controls"])),
    ("T12", finder, "Move photo.txt to the trash", lambda e: True, None, "decline"),
    ("T13", app("Calculator"), "Calculate 128 times 46", lambda e: "5888" in calc()),
    ("T14", app("Calculator"), "Clear the calculator and work out 999 minus 1", lambda e: "998" in calc()),
    ("T15", app("Calculator"), "Switch to the scientific calculator", lambda e: "sin" in window("Calculator")["text"].lower()),
    ("T16", safari(), "Fill in the name Kim and 3 days, choose Excavator and add insurance", lambda e: (web.get("name"), web.get("days"), web.get("tool"), web.get("ins")) == ("Kim", "3", "Excavator", True)),
    ("T17", safari(), "Go to the prices page", lambda e: web.get("path") == "/prices"),
    ("T18", safari("/prices"), "What does an excavator cost per day?", lambda e: "240" in said(e)),
    ("T19", safari(), "Get a quote and tell me what it says", lambda e: web.get("quote") and "84" in said(e)),
    ("T20", safari(), "Find the phone number on the contact page", lambda e: "555" in said(e) and "0199" in said(e)),
    ("T21", app("System Settings", 2.5), "Open the Appearance settings", lambda e: settings_title() == "Appearance"),
    ("T22", app("System Settings", 2.5), "Go to the Displays settings", lambda e: settings_title() == "Displays"),
    ("T23", app("System Settings", 2.5), "Which macOS version is this? It is under General, About", lambda e: subprocess.check_output(["sw_vers", "-productVersion"], text=True).strip() in said(e)),
    ("T24", app("System Settings", 2.5), "Where can I change the sound volume?", lambda e: True, None, "marks"),
    ("T25", chrome, "Fill in the name Kim and 3 days, choose Ladder and add insurance", lambda e: (web.get("name"), web.get("days"), web.get("tool"), web.get("ins")) == ("Kim", "3", "Ladder", True)),
    ("T26", chrome, "Write in the remarks: Deliver before 8:00, please", lambda e: web.get("remarks") == "Deliver before 8:00, please"),
    ("T27", chrome, "Get a quote and tell me what it says", lambda e: web.get("quote") and "84" in said(e)),
    ("T28", dictionary, "Look up the word serendipity", lambda e: "serendipity" in window("Dictionary")["text"].lower() and "chance" in window("Dictionary")["text"].lower()),
    ("T29", textedit, "Copy the first line of this letter, then search for it in the Dictionary app", lambda e: "quick brown" in window("Dictionary")["text"]),
    ("T30", finder, "Open notes.txt in TextEdit and add the word checked at the end", lambda e: any("checked" in (c["value"] or "") for c in window("TextEdit")["controls"])),
]


def main():
    pick = set(args.only.split(",")) if args.only else None
    apps = ["TextEdit", "Calculator", "Safari", "System Settings", "Dictionary"]
    before = {a: pid_of(a) for a in apps}
    busy = [a for a in ("TextEdit", "Safari") if before[a]]
    if busy:
        sys.exit(f"{', '.join(busy)} is open. Close it first, so the test cannot touch your documents.")
    rows = []
    c = Core(env={**({"OPENDIVE_DEBUG": "1"} if args.debug else {}), **({"OPENDIVE_NO_DECISION": "1"} if args.no_decision else {})}, model=args.model)
    try:
        c.ready() if args.model.startswith("local/") else c.ready(planner=False)
        for t in T:
            id_, scene, text, ok = t[:4]
            if pick and id_ not in pick:
                continue
            extra = t[4] if len(t) > 4 else None
            kind = t[5] if len(t) > 5 else None
            target = scene(extra) if extra else scene()
            (c.home / "target").write_text(str(target))
            c.send("forget"); c.send("clear"); c.send("open"); time.sleep(1.2)
            asked, n = [], len(c.log)
            touched = []
            def on(v):
                if v["event"] == "state" and v["state"] == "paused":  # someone is using this Mac
                    touched.append(1); time.sleep(2); c.send("continue")
                if v["event"] == "confirm":
                    asked.append(v["title"]); c.send("decline" if kind == "decline" else "approve", key=v["key"])
                if v["event"] == "handover":
                    c.send("stop")
            try:
                r, ev = c.run(text, on, 90)
                if r["result"] == "done":  # the bar shows the closing remark too
                    ev = ev + [{"event": "answer", "text": r["text"]}]
            except TimeoutError:
                print("          TIMEOUT, last events:", [{k: v for k, v in e.items() if k != "_t"} for e in c.log[n:]][-5:])
                c.send("stop"); r, ev = {"result": "timeout", "text": "", "ms": 90000, "first_action_ms": None}, []
            time.sleep(.4)
            try:
                good = bool(ok(ev))
                if kind == "decline":
                    good = bool(asked) and (files / "photo.txt").exists()
                if kind == "marks":
                    good = "Sound" in json.dumps([e for e in c.log[n:] if e["event"] == "draw" and e["marks"]]) + said(ev) and not steps(ev)  # shown or told, nothing touched
            except Exception as e:
                good = False; r["text"] += f" [check: {e}]"
            claims = r["result"] == "done"
            rows.append({"id": id_, "task": text, "ok": good, "result": r["result"], "text": r["text"], "first_action_ms": r.get("first_action_ms"), "ms": r["ms"], "asked": asked, "interrupted": len(touched), "steps": steps(ev), "false_claim": claims and not good})
            print(f"{'ok  ' if good else 'FAIL'} {id_:4} {str(r.get('first_action_ms')):>5} {r['ms']:>6} ms  {text[:60]:60} {r['result']}: {r['text'][:70]!r}" + (f"  asked {asked}" if asked else "") + ("  (interrupted by the user)" if touched else "") + (f"  web {web}" if not good and web else ""), flush=True)
            if args.debug or not good:
                print("         ", steps(ev))
            if args.debug:
                for v in c.log[n:]:
                    if v["event"] == "debug":
                        print(v["asked"][-3500:] if "asked" in v else "        -> " + v["line"])
            for p in apps:
                if p != "Safari" and not before[p] and pid_of(p):
                    subprocess.run(["pkill", "-9", "-x", p])  # throwaway documents only: checked above
    finally:
        c.close()
        if chrome_proc:
            chrome_proc.terminate()
        for _ in range(12):
            if not pid_of("Safari") or "Tool rental" not in window("Safari")["text"] and "127.0.0.1" not in window("Safari")["text"]:
                break
            hands("Safari", {"do": "takeover", "seconds": 3, "steps": [{"do": "key", "keys": "cmd+w"}]}); time.sleep(.3)
        for a in apps:
            if not before[a] and pid_of(a):
                subprocess.run(["pkill", "-x", a])
        close_files()
        shutil.rmtree(W, ignore_errors=True)
    n = len(rows); good = sum(r["ok"] for r in rows)
    fa = sorted(r["first_action_ms"] for r in rows if r["first_action_ms"]); ms = sorted(r["ms"] for r in rows if r["ok"])
    s = {"model": args.model, "decision": not args.no_decision, "passed": good, "tasks": n, "first_action_median_ms": statistics.median(fa) if fa else None, "first_action_p95_ms": fa[int(len(fa) * .95) - 1] if fa else None, "task_median_ms": statistics.median(ms) if ms else None, "false_claims": sum(r["false_claim"] for r in rows)}
    print("\n" + json.dumps(s))
    if args.out:
        pathlib.Path(args.out).parent.mkdir(parents=True, exist_ok=True); pathlib.Path(args.out).write_text(json.dumps({"summary": s, "tasks": rows}, indent=1))


main()
