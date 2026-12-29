# OpenDive

A Mac app that does what you say or type, in the apps you already use. It runs on models on your Mac, or on a provider you connect.

Press **⌥ Space**, then type or speak:

- "Fill in the name Kim and 3 days, choose Excavator and add insurance"
- "Rename invoice.txt to invoice-2026.txt"
- "Where can I change the sound volume?"
- "Tell me when the export is finished"
- "Do that again", or choose **Remember** after a request and ask in the same words later

OpenDive asks before it sends, pays, deletes, shares or installs anything. Press Escape twice to stop it.

## Requirements

- An Apple silicon Mac with macOS 26 or later
- A planning model (below), or an API key for a provider you already use
- 2.7 GB for the decision model, which always runs on your Mac

| Planning model | Memory | Download | Tasks passed |
|---|---|---|---|
| Qwen4 35B | 48 GB or more | 33.5 GB | 30 of 30, three times |
| Qwen3.5 9B | 24 to 36 GB | 5.7 GB | 26 of 30 |
| Qwen3.5 4B | 16 GB | 2.7 GB | 25 of 30 |

The tasks are in `bench/run.py`. The small models sometimes say a task is done when it is not: 3 times each in the runs above. On a 16 GB Mac a connected provider is likely the better choice.

## Build and run

You need Xcode and Rust.

```bash
scripts/build.sh
open dist/OpenDive.app
```

The first start opens Setup. Allow **OpenDive Core** under Accessibility, Screen Recording and Input Monitoring, then pick a model or connect a provider.

The build is signed with a certificate made on your Mac, so it only runs there. For other Macs, see `scripts/release.sh`; it needs an Apple Developer ID.

## What leaves your Mac

- **With a model on your Mac:** nothing.
- **With a connected provider:** your request and the text of the window in use, after you submit. Pictures are only sent if you allow them for that provider. Password fields are never read, and password managers are never sent.
- Your voice is turned into text on your Mac. API keys are kept in the Keychain.
- Remembered requests are stored on your Mac in `tasks.json`, including the text they type. Remove them in Settings.

## Tests

```bash
cargo test                          # units
scripts/fixture.sh                  # builds the test app
cargo build --release
python3 tests/e2e.py                # the core against the test app
python3 tests/providers.py --real   # the four provider formats
python3 tests/ui.py                 # the built app, including voice
python3 bench/run.py                # 30 tasks in real Mac apps
python3 bench/speed.py --check      # time per path; fails if over 10% slower than the saved run
python3 bench/when.py               # how well "tell me when" judges
```

The terminal needs the same three permissions. The tests briefly bring apps to the front.

## More

- `design/technical-design.md`: how it works and what is not built yet
- `THIRD-PARTY.md`: licenses of the parts it uses
