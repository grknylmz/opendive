<div align="center">

<img src="assets/icon.png" width="112" alt="OpenDive icon">

# OpenDive

**Say or type what you want done. OpenDive does it in the Mac apps you already use.**

Runs on models on your Mac, or on a provider you connect.

![macOS 26+](https://img.shields.io/badge/macOS-26%2B-0d5c63) ![Apple silicon](https://img.shields.io/badge/Apple%20silicon-required-0d5c63) ![License: MIT](https://img.shields.io/badge/license-MIT-ff5a36)

</div>

![OpenDive fixes the spelling in a TextEdit letter and adds a closing line. The letter is shown before and after.](docs/hero.png)

<p align="center"><i>The request: "Fix the spelling mistakes and add a last line: Kind regards, Sam"</i></p>

## What it does

Press **⌥ Space** in any app, then type or speak.

| | |
|---|---|
| **Does things in your apps**<br>"Fill in the name Kim and 3 days, choose Excavator and add insurance"<br><br>**Answers from the window**<br>"When does the rental end?" | ![The bar answers: The rental runs until Friday.](docs/answer.png) |
| **Asks before risky steps**<br>It shows exactly what it is about to send, pay, delete, share or install, and waits for you. | ![The bar asks "Send this?" with the recipient and message, and offers Send and Don't send.](docs/confirm.png) |
| **Tells you when something has happened**<br>"Tell me when the sync is complete". Go on working in the meantime. | ![The bar watches an app: Tell me when the sync is complete.](docs/watching.png) |
| **Listens**<br>Speak a request, then correct it: "Set the country to Brazil instead". Your voice is turned into text on your Mac. | ![The bar is listening and has set the country to Brazil.](docs/voice.png) |
| **Remembers**<br>Choose Remember and ask in the same words later, or say "do that again". It runs without planning anew. | ![The bar shows a remembered request that ran again, with an Undo button.](docs/remembered.png) |

It can also **show you where** something is, by pointing at it: "Where can I change the sound volume?"

Press **Escape twice** to stop. If you use the app it is working in, it pauses.

## Status

This is an early version, developed and tested on one Mac (M5 Max, 128 GB).

- There is no ready-made download yet. You build it yourself, which takes a few commands.
- The tests borrow the permissions of the terminal they run in. The app has not yet been tested with permissions of its own.
- No real online provider has been tried yet. The provider formats are tested with recorded replies and a local server.
- Mail, Notes, Calendar and Electron apps have not been tested.

## Get started

You need an Apple silicon Mac with macOS 26 or later, Xcode and [Rust](https://rustup.rs).

```bash
git clone https://github.com/grknylmz/opendive.git
cd opendive
scripts/build.sh
open dist/OpenDive.app
```

The first start opens Setup:

1. Allow **OpenDive Core** under Accessibility, Screen Recording and Input Monitoring.
2. Download the decision model (2.7 GB). It always runs on your Mac.
3. Pick a planning model, or connect a provider.

The build is signed with a certificate made on your Mac, so it only runs there. For other Macs, see `scripts/release.sh`. It needs an Apple Developer ID.

## Choose a model

| ![Models page with three local models](docs/models.png) | ![Connect page with a list of providers](docs/connect.png) |
|---|---|

**On your Mac**

| Model | Memory | Download | Tasks passed | Wrongly said "done" |
|---|---|---|---|---|
| Qwen4 35B | 48 GB or more | 33.5 GB | 30 of 30, three times | 0 |
| Qwen3.5 9B | 24 to 36 GB | 5.7 GB | 26 of 30 | 3 |
| Qwen3.5 4B | 16 GB | 2.7 GB | 25 of 30 | 3 |

The [30 tasks](bench/run.py) run in Finder, Safari, Chrome, TextEdit, Calculator, System Settings and Dictionary. Results are checked in the files or apps, not by asking the model. The same tasks were used to find and fix problems, so expect lower scores on new ones. The memory limits are estimates.

**With a provider:** Anthropic, OpenAI, Google, OpenRouter and many others with an API key, or any compatible address. Ollama and LM Studio are found by themselves. OpenDive never switches models on its own.

## Speed

Median times with Qwen4 35B on an M5 Max, over 50 requests each:

| Request | Time |
|---|---|
| "Scroll down" | 91 ms |
| "Press Save" | 152 ms |
| First step of a planned request | 337 to 528 ms |
| Three steps, finished | 711 ms |

Measured in a test app with [`bench/speed.py`](bench/speed.py), one second after the bar opens. The times include checking the result.

## Privacy

- **With a model on your Mac**, your requests and windows stay there.
- **With an online provider**, your request and the text of the window in use are sent after you submit. Pictures are only sent if you allow them for that provider.
- Password fields are never read. Windows of common password managers are never sent, and you can add other apps to that list.
- API keys are kept in the Keychain.
- Remembered requests are stored on your Mac, including the text they type. You can remove them in Settings.

## How it works

```mermaid
flowchart LR
  You["You"] --> Bar["Bar and voice (Swift)"]
  Bar <--> Core["OpenDive Core (Rust)"]
  Core <--> Planner["Planning model, local or connected"]
  Core <--> Decision["Decision model, always local"]
  Core <--> Apps["Your apps"]
```

Core reads the window through macOS Accessibility and sends its text to the planning model, which writes short steps such as `click e7`. Each step is checked and run while the next is still being written. Fixed rules decide what needs your approval, and the small decision model helps with unclear cases. Simple commands need no planning at all.

The full story is in the [technical design](design/technical-design.md), including what is not built yet.

## Tests

The terminal needs the same three permissions. The tests briefly bring apps to the front.

```bash
scripts/fetch-llama.sh && scripts/fixture.sh && cargo build --release

cargo test                          # units
python3 tests/e2e.py                # Core against a test app
python3 tests/providers.py --real   # the four provider formats
python3 tests/ui.py                 # the built app, including voice
python3 bench/run.py                # 30 tasks in real Mac apps
python3 bench/speed.py --check      # fails if over 10% slower than the saved run
python3 bench/when.py               # how well "tell me when" judges
```

If the default macOS SDK does not work with your Xcode, run `. scripts/sdk.sh` first.

## License

[MIT](LICENSE). Parts by others are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
