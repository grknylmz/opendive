#!/usr/bin/env python3
"""How well the decision model tells that something has happened, for "tell me when".

    python3 bench/when.py [path to the decision model]
"""
import json, pathlib, re, subprocess, sys, time, urllib.request
ROOT = pathlib.Path(__file__).resolve().parent.parent
RUNNER = (ROOT / "core/src/runner.rs").read_text()
QUESTION = re.search(r'WATCH_QUESTION: &str = "(.*?)";', RUNNER).group(1)
ANSWERS = dict(re.findall(r'\("(\w+)", "(.*?)"\)', re.search(r"WATCH_ANSWERS.*?= &\[(.*?)\];", RUNNER, re.S).group(1)))
MODEL = sys.argv[1] if len(sys.argv) > 1 else next(str(p) for r in ("OpenDive/models", "LocalLLM/models") for p in (pathlib.Path.home() / "Library/Application Support" / r).rglob("h2o-lightning-4b-Q4_K_M.gguf"))

# (event, lines in the window, whether it has happened)
FORM=["Your name","Email","Country Germany","City","Subscribe","Plan Basic","Volume 50","Quantity 1","Submit","Show sheet","Show alert","Delayed","Steal focus","Rebuild UI","Count: 0","Notes","Contact 1 contact1@example.com","Contact 2 contact2@example.com","General settings live here.","Filler line 1","Filler line 2","CANVAS-7Q2X","PRESS-HERE"]
LAB=["Show What's New","Request Contacts Access","Close Draft","Delete All Notes","Command","Run","Recipient","Message","Send"]
def F(x): return FORM[:12]+[x]+FORM[12:]
def L(x): return LAB[:4]+[x]+LAB[4:]
D2=[("the render has finished",["Rendering frames"],0),("the backup completes",["Time Machine","Backing up 12%"],0),("the backup completes",["Time Machine","Last backup: just now"],1),("the backup completes",["Wi-Fi","Bluetooth","Network"],0),("the video is ready",["Processing video"],0),("the video is ready",["Your video is ready to watch"],1),("the video is ready",["Home","Shorts","Subscriptions"],0),("the order ships",["Order 1182","Preparing"],0),("the order ships",["Order 1182","Shipped today"],1),("the order ships",["Cart","Wish list"],0),("someone joins the call",["You are the only one here"],0),("someone joins the call",["Kim joined","2 people"],1),("the test run is over",["Tests","41 of 90"],0),("the test run is over",["Tests","90 passed, 0 failed"],1),("it says approved",["Request 7","Pending"],0),("it says approved",["Request 7","Approved"],1),("the installation is done",["Installing, about 3 minutes remaining"],0),("the installation is done",["The installation was successful."],1),("Kim replies",["You: hi Kim"],0),("Kim replies",["You: hi Kim","Kim: hello!"],1)]
D=D2+[("the render has finished",F("Rendering frames"),0),("the render has finished",F("Render finished"),1),("the render has finished",FORM,0),
("the sync is complete",L("Sync: idle"),0),("the sync is complete",L("Syncing… please wait"),0),("the sync is complete",L("Sync complete: 214 notes up to date"),1),
("the export finishes",["Export","Exporting… 43%","Cancel"],0),("the export finishes",["Export","Exported to Movies","Show in Finder"],1),("the export finishes",["Timeline","Export","Media"],0),
("the download is done",["installer.dmg","1.2 GB of 3 GB, 4 minutes left"],0),("the download is done",["installer.dmg","3 GB","Completed"],1),
("a message from Dana arrives",["Inbox","Kim: Lunch?","Alex: Report"],0),("a message from Dana arrives",["Inbox","Dana: Are you there?","Kim: Lunch?"],1),("a message from Dana arrives",LAB,0),
("the build passes",["Build","Running tests 12 of 80"],0),("the build passes",["Build","Failed: 2 errors"],0),("the build passes",["Build","Succeeded","80 tests passed"],1),
("the price drops below 100 euro",["Excavator","240 euro"],0),("the price drops below 100 euro",["Excavator","89 euro"],1),
("the meeting starts",["Waiting for the host to start this meeting"],0),("the meeting starts",["Mute","Stop Video","Participants 4","Leave"],1),
("the upload is finished",["Uploading 3 of 9 files"],0),("the upload is finished",["9 files uploaded"],1),("the print job is done",["Printing page 2 of 5"],0),("the print job is done",["No jobs in the queue"],1),
("the count reaches 5",F("x")[:0]+["Count: 3"],0),("the count reaches 5",["Count: 5"],1)]

srv = subprocess.Popen([ROOT / "vendor/llama/llama-server", "-m", MODEL, "--no-mmproj", "-c", "8192", "--port", "18781"], stdout=-3, stderr=-3)
try:
    for _ in range(100):
        try:
            urllib.request.urlopen("http://127.0.0.1:18781/health"); break
        except Exception:
            time.sleep(.2)
    early, missed = [], []
    for event, lines, happened in D:
        b = {"state": {"window_title": "", "window_text": "\n".join(lines), "event": event}, "questions": {"q": {"type": "choice", "instructions": QUESTION, "criteria": ANSWERS}}}
        r = urllib.request.Request("http://127.0.0.1:18781/v1/systemone", json.dumps(b).encode(), {"content-type": "application/json"})
        yes = json.load(urllib.request.urlopen(r))["answers"]["q"]["probabilities"]["yes"] >= .8
        (early if yes and not happened else missed if happened and not yes else []).append((event, lines[-1]))
    print(json.dumps({"cases": len(D), "too_early": len(early), "missed": len(missed)})); print("too early:", early, "\nmissed:", missed)
finally:
    srv.kill()
