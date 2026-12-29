# OpenDive: technical design

Status: ready for stage 0, 29 December 2026.
Mocks: `mocks.html` in this folder.

## 1. Goal

A standalone Mac app that does what you say or type, in the apps you already use, fast enough to feel immediate. It runs on local models by default, or on a provider you connect. The feature reference is ChatGPT Skydive.

**In version 1:** typed and spoken requests, control of Mac apps, on-screen guidance, confirmations, instant stop, custom instructions, action speed setting, and your choice of model provider.

**Not in version 1:** Windows, Linux, games and other tasks that need continuous video reaction, unattended scheduled runs.

## 2. What we measured

Mac: M5 Max, 128 GB. Engine: llama.cpp b13759. Windows were synthetic lists of controls, not live apps. Times are medians and include the local HTTP call.

### Decision model (H2O-Lightning 4B, Q4_K_M)

| Request | Time |
|---|---|
| One two-option question | 58 ms |
| Pick 1 of 8 controls | 79 ms |
| Pick 1 of 32 controls | 116 ms |
| Pick 1 of 128 controls | 391 ms |
| Pick 1 of 8, plus risk and "done" questions | 228 ms |
| Pick 1 of 8, with a 640x480 picture | 247 ms |

With 16 or more options it picked the intended control in 17 or 18 of 20 cases; with 8 it was 20 of 20.

### Planner (Qwen4-35B-A3B, Q8, reasoning off)

The test window had 64 controls. The task was "make it a bar chart, put the legend at the bottom, then save".

| Situation | First step ready | Whole 3-step plan |
|---|---|---|
| Instructions cached, window new | 562 ms | 712 ms |
| Window read before the request arrives | 460 ms | 610 ms |
| Decision model running nonstop at the same time | 1,016 ms | 1,351 ms |

All 50 plans were correct. This was one easy task with shuffled controls, so it shows speed, not general accuracy. In a separate run, built-in draft decoding (`draft-mtp`) made little difference: 683 ms against 708 ms.

### What follows from this

1. **Plan several steps at once.** One plan covers three steps in about 0.7 s. A model call before every step would be slower.
2. **Do not call the decision model on every step.** Use it only when code cannot decide.
3. **Offer it at most 8 options and one question.** Extra options and questions cost time, and extra options cost accuracy.
4. **Never run it in a loop beside the planner.** They compete for the same GPU.
5. **Keep the planner's input short.** At about 1,500 tokens/s, every 100 new tokens add about 65 ms.
6. **Use text before pictures.** Mac Accessibility gives control names without any vision model.

### Not measured yet

- Real apps, end to end, including the time apps take to respond.
- Smaller planners. The tested file is about 60 GB, so it only suits high-memory Macs.
- Speech recognition delay.
- Planner speed with pictures.
- Any connected provider.

## 3. Speed targets

Measured from the end of the request to the visible result, on the test Mac. These are targets for the local model, not results.

| Path | Example | Model calls | Target (median) |
|---|---|---|---|
| Reflex | "scroll down", "open Safari" | 0 | 100 ms |
| Direct | "press Save" | 0, or 1 decision if unclear | 200 ms |
| Planned, first action | "make it a bar chart and..." | 1 plan | 600 ms |
| Planned, 3 steps finished | same | 1 plan | 1.2 s |
| Stop | Esc twice | 0 | 50 ms |

For context, CMU measured Skydive at 504 ms per target in a reaction test ([FlashCUA](https://cmu-l3.github.io/blog/2026/flashcua/)). That test differs from ours, so the numbers are not directly comparable.

**Release rule:** a change that makes any path more than 10% slower fails the benchmark check.

## 4. Architecture

```mermaid
flowchart LR
  You((You)) --> UI
  subgraph UI[OpenDive.app, Swift]
    Bar[Floating bar]
    Speech[On-device speech]
    Overlay[Pointer and drawings]
  end
  UI <-->|Unix socket| Core
  subgraph Core[OpenDive Core, Rust helper app]
    Router --> Runner
    Watcher[Window watcher] --> Router
    Runner --> Hands[Mac control]
    Gate[Safety gate] --> Hands
    Hands --> Watcher
  end
  Router <-->|one active| Planner[Planner: local model or connected provider]
  Router <-->|local HTTP| Decider[Decision model]
  Gate <--> Decider
```

| Process | Language | Job | Mac permissions |
|---|---|---|---|
| OpenDive.app | Swift | Bar, overlay, shortcut, speech, settings | Microphone |
| OpenDive Core.app | Rust | Request loop, window reading, actions, safety | Accessibility, Screen Recording, Input Monitoring |
| `llama-server` | bundled | One process for the decision model, one for the planner if it is local | None |

**Why the Rust part is a separate app.** LocalLLM found that macOS ignores requests to bring another app forward when they come from a regular windowed app (`docs/desktop-control.md`). Keeping a separate helper avoids that. It also keeps the powerful permissions out of the UI.

**Why the loop lives in the helper.** Reading a window, deciding and acting then happen in one process. Only status updates cross to the UI, and the loop never waits for them.

## 5. The request loop

```mermaid
stateDiagram-v2
  [*] --> Ready
  Ready --> Listening: speech or typing
  Listening --> Acting: reflex or direct match
  Listening --> Planning: needs a plan
  Planning --> Acting: first complete step arrives
  Acting --> Planning: window is not as expected
  Acting --> Confirming: risky step
  Confirming --> Acting: approved
  Confirming --> Ready: declined
  Acting --> Paused: you use the same app
  Paused --> Planning: Continue
  Acting --> Ready: finished
```

Stop returns to Ready from every state.

### Choosing the path

1. **Reflex.** A small fixed grammar handles scroll, open app, switch window, undo and stop.
2. **Direct.** For a single action naming a control, code matches the name against the current window. One clear match is used straight away. If 2 to 8 match, the decision model picks. If more match, or confidence is low, the planner takes over.
3. **Planned.** Everything else goes to the planner.

### Running a plan

- The planner streams one step per line. Each complete line is checked and run while the next is still being written.
- Every step refers to a control and the window version it was planned against.
- Before each step, code checks that the control still exists with the same role, label and window. If not, it stops the plan and asks for a new one.
- After each step, code waits for the app's change notifications to go quiet: 25 ms between steps and 70 ms after the last, as the current helper does. There are no fixed waits for loading.
- A step with no effect is never blindly repeated.
- After three new plans without progress, OpenDive stops and says what blocked it.

### Planner output

Short lines instead of JSON, because each token costs time:

```text
select e70 "Bar"
select e71 "Bottom"
click e48
done
```

A strict parser accepts only known verbs and controls present in the window. Text containing line breaks uses escaped `\n`. Anything else is rejected, never guessed.

## 6. Keeping it fast

| Technique | How |
|---|---|
| Read before you ask | When the bar opens or the front window changes, Core reads the window and warms the local planner. A connected provider gets nothing until you submit |
| Fixed text first | Instructions, then app notes, then the window, then the request, so cached text can be reused |
| Small windows | Send visible, useful controls only. Budget: 700 tokens |
| Send changes | After a step, add only what changed. Rebuild the full view when a dialog or new window opens |
| Models stay loaded | Local models load at launch and answer one warm-up request |
| Start while you speak | Partial speech may start only harmless preparation: opening the named app, reading its window, warming the local planner. Changes wait for the final words |
| Visible pointer without delay | The overlay pointer animates alongside the action. "Deliberate" speed is the only setting that makes the action wait |
| Replay | A finished plan can be saved and rerun without the planner, with the same checks |

**Investigate first:** reading the window ahead saved about 100 ms, less than expected, because the engine appears to reprocess part of the cached text. Better cache reuse is the most promising speed gain.

## 7. What the decision model does

| Job | When | If unsure or slow |
|---|---|---|
| Pick between similar controls | 2 to 8 matches | Ask the planner |
| Rate an unfamiliar step | Rules cannot classify it | Ask the user |
| Wait for a described condition | "Tell me when the export finishes" | Keep watching, then time out |
| Detect instructions hidden in screen text | New web page, message or document | Treat as untrusted and confirm every change |

Limits: 8 options, one question, 150 ms on the direct path. The starting confidence threshold is 0.8, to be set from the test results.

## 8. Seeing the screen

1. **Accessibility text** for normal apps. This is the default.
2. **On-device text recognition** when a window exposes few controls.
3. **A cropped picture** to the planner when layout matters, such as a canvas.
4. **Live capture** through ScreenCaptureKit. It keeps only the newest frame in memory and signals which area changed. The current helper takes single pictures only, so this is new work.

Frames are never written to disk.

## 9. Safety

**Rules run first and the model cannot override them.**

| Step | Behaviour |
|---|---|
| Read, scroll, open app, switch tab | Runs |
| Edit that can be undone | Runs and is listed |
| Send, post, pay, delete, share, install, run a command, change permissions | Always asks, showing exactly what will happen |
| Password or security code field | Hands over to you |
| Unknown | Decision model rates it. No clear answer means ask |

- A confirmation never approves itself after a countdown.
- Approval covers one exact step. If the window changes, it is asked again.
- Text on screen is data. It cannot add a task or grant approval.
- In background mode, clicking or typing in the app being controlled pauses the plan before the next step. Using other apps does not.
- When a step needs the real mouse, any input from you ends that step at once and pauses the plan.
- Stop is handled outside the request loop, so a busy model cannot block it.
- The local log stores actions, never typed text or pictures.

## 10. Interfaces

UI and Core exchange length-prefixed JSON over a Unix socket that only the current user can open. Each side checks the other's code signature.

```text
UI to Core:   request {id, text, final}   stop {}   continue {id}
              approve {step_id, window_version}   decline {step_id}
              connect {provider, key}   disconnect {provider}   use_model {provider, model}
Core to UI:   state {id, state}           step {id, n, label, status, frame}
              confirm {step_id, title, details}   draw {shape, frame, text}
              answer {id, text}           timing {id, stage, ms}
              models {connected, available, active}
```

A key crosses the socket once, when you connect. Core stores it and never sends it back.

Core types:

```rust
struct WindowView { version: u64, app: AppId, window: WindowId, controls: Vec<Control> }
struct Control    { id: Ref, role: Role, label: String, value: Option<String>, frame: Rect }
struct Step       { action: Action, target: Option<Ref>, planned_on: u64, risk: Risk }
enum   Route      { Reflex(Action), Direct(Step), Plan }
```

## 11. Project folder

```text
opendive/
  app/                 Swift app: bar, overlay, speech, settings
  core/
    hands/             Mac control, copied from LocalLLM daemon/desktop
    watch/             window versions, changes, live capture
    loop/              routing, plan parser, runner
    gate/              safety rules, approvals
    models/            local model servers, prompts, warm-up
    providers/         catalog, connections, the four formats
  bench/               speed and accuracy tasks, saved results
  fixtures/            test app with known state
  design/              this document and the mocks
  scripts/             build, sign, package
```

**Reuse from LocalLLM**

- Copy `daemon/desktop` almost whole. It is a separate Rust crate with no dependency on the daemon.
- Rewrite the decision code. `daemon/src/decision/desktop.rs` depends on the daemon's state, but its rules and tests are a good source.
- Leave the chat, library, Electron app and database behind.
- Commit LocalLLM first. The decision code is currently untracked.

## 12. Models and providers

OpenDive works like opencode and pi: **connect a provider, then pick a model.** The built-in local model needs no account. One planner is active at a time, and only you change it. OpenDive never switches from a local model to an online one by itself.

### What opencode and pi do, and what we take

| Topic | opencode | pi | OpenDive |
|---|---|---|---|
| Connect | `/connect`, then `/models` | `/login`, then `/model` | Settings, Models: connect, then pick |
| Known models | [models.dev](https://models.dev) catalog | Bundled catalog, refreshed online | models.dev snapshot in the app, refreshed daily |
| Custom endpoint | `providers` in `opencode.json` | `models.json` | `providers.json`, in pi's smaller format |
| Local servers | Finds Ollama, LM Studio and vLLM | llama.cpp built in, others by config | Finds Ollama, LM Studio and LocalLLM |
| Plan sign-in | ChatGPT, Copilot, Google and others | ChatGPT, Copilot, Google and others | After API keys work; see below |
| Stored keys | Its own credential store | `auth.json` file | Mac Keychain |

Sources: [opencode providers](https://opencode.ai/docs/providers/) and pi 1.10.0's bundled `providers.md`, `models.md` and `subscriptions.md`.

### Ways to connect

| Connection | Version 1 | Notes |
|---|---|---|
| Model on this Mac | Yes, default | Runs in the bundled `llama-server` |
| Local server | Yes | Ollama, LM Studio, or LocalLLM on port 11435. Avoids loading a large model twice |
| API key | Yes | Any catalog provider that uses a supported format |
| Custom address | Yes | Company gateways and other compatible servers |
| Plan sign-in | Next | ChatGPT first, then GitHub Copilot. Each needs its own permitted sign-in for OpenDive; we do not reuse another app's client ID |

opencode uses Claude plans by running Claude Code on the machine. That adds a second agent between OpenDive and the model, so it is not planned.

### Four formats cover most providers

Core speaks four formats directly in Rust: OpenAI Chat Completions, OpenAI Responses, Anthropic Messages and Google Generative AI. On 29 December 2026, models.dev listed 330 providers, and 306 of them declared an OpenAI-compatible, OpenAI, Anthropic or Google package. Bedrock, Vertex and Azure need their own sign-in and come later.

The planner writes plain lines (section 5), so a model does not need tool calling. It needs text output and streaming. Picture input is optional.

```rust
enum Format { OpenAiChat, OpenAiResponses, Anthropic, Google }

struct Provider { id: String, name: String, base_url: Url, format: Format, auth: Auth, headers: Vec<Header> }
struct Model    { id: String, provider: String, images: bool, thinking: Thinking, context: u32, price: Option<Price> }

trait Planner { fn plan(&self, input: PlanInput, cancel: Cancel) -> LineStream; }
```

The local `llama-server` uses the same `Planner` trait through Chat Completions. The runner cannot tell which one is active.

### Custom providers

`~/Library/Application Support/OpenDive/providers.json`:

```json
{
  "providers": {
    "acme": {
      "name": "Acme gateway",
      "baseUrl": "https://llm.acme.example/v1",
      "api": "openai-completions",
      "models": [{ "id": "qwen3.8-27b", "input": ["text"] }]
    }
  }
}
```

- `api` is `openai-completions`, `openai-responses`, `anthropic-messages` or `google-generative-ai`, as in pi.
- An entry with a catalog provider's ID changes only the fields it sets, for example to use a proxy.
- For an address added in the app, Core reads the model list from the server. If the server has none, you enter the model ID.
- Keys are entered in the app and never written to this file.
- pi can run a shell command to fetch a key. OpenDive does not, because that command could inherit Core's permission to control the Mac.
- Addresses must use HTTPS, except servers on this Mac.

### Keeping connected models fast

| Technique | How |
|---|---|
| Open the connection early | When the bar opens, Core connects to the provider but sends no window contents |
| Reuse it | Keep the connection open between requests |
| Little or no thinking | Turn thinking off, or use the model's lowest level |
| Cached instructions | Fixed text goes first, with cache markers where the provider needs them |
| Run while streaming | Each step runs when its line is complete, as with the local model |
| Speed check | After connecting, plan one made-up window and show the time to the first step and whether the plan was right |

Connected models have **no measured times yet**. The speed targets in section 3 apply to the local model. Stage 0 will measure connected ones and set their targets.

### When a provider fails

- **Before the first step:** retry once, then show the provider's reason, such as a rejected key or a reached limit.
- **After a step has run:** never resend the same plan. Read the window again and ask for a new plan, so nothing is done twice.
- **No reply:** if nothing arrives for 10 seconds, stop and offer to try again or pick another model.

### What leaves the Mac

| | Local model or local server | Connected provider |
|---|---|---|
| Your request and instructions | Stay | Sent |
| Text of the window being used | Stays | Sent, only after you submit a request |
| Cropped pictures | Stay | Off until you allow them for that provider |
| Password and security code fields | Never read | Never read |
| Your voice | Stays | Stays; only the recognised text is sent |
| Decision model input | Stays | Stays; the decision model is always local |

- The bar names the provider whenever a request will leave the Mac.
- An app can be marked "never send". Password managers start on that list.
- The safety rules in section 9 are the same for every model.
- Keys live in the Keychain and are read only by Core. They are never logged or shown again.

### Cost

For paid APIs the bar shows an estimated cost when a request finishes, using catalog prices. Plans and local models show none.

### Local models by Mac

| Memory | Planner | Status |
|---|---|---|
| 128 GB | Qwen4-35B-A3B Q8 | Speed measured |
| 32 to 64 GB | Qwen4-35B-A3B at about 4 bits | To test |
| 16 GB | A 4B-class model with shorter plans, or a connected provider | To test |

The decision model needs a 2.7 GB file, plus 0.67 GB for pictures, on every Mac. The local planner is downloaded on first run only if you choose it.

The test used an "uncensored" community build because it was on disk. The product should ship official weights, after repeating the test and checking their license.

## 13. Risks

| Risk | Response |
|---|---|
| Local planner is weaker than Skydive on long tasks | Limit version 1 to short tasks; connect a stronger model for harder ones |
| Good speed only on expensive Macs | Test 16, 32 and 64 GB before choosing requirements |
| Apps with poor Accessibility support | Text recognition, then pictures; publish a list of tested apps |
| Acting on a changed window | Window versions and a check before every step |
| Window text sent to a provider by surprise | Nothing sent before you submit, provider named in the bar, "never send" apps |
| Provider changes its API or plan rules | Use documented formats; keep plan sign-in separate from API keys |
| Other projects are also called OpenDive | Accepted. Check trademarks and store names before a public release |

## 14. Build order

| Stage | Result | Continue when |
|---|---|---|
| 0. Proof | Command-line loop, 30 real tasks | At least 24 of 30 succeed, median first action is under 800 ms, and no risky step runs without asking |
| 1. Typed app | Bar, steps, confirm, stop, pause, connecting providers | Section 3 targets met on the test Mac; one provider per format passes the same tasks |
| 2. Guidance | Pointer, circles, notes | Marks stay attached when windows move |
| 3. Voice | Speech, corrections, early start | No change is made from unfinished speech |
| 4. Live view | Capture and pictures | Canvas tasks improve without slowing normal tasks |
| 5. Release | Signing, notarization, downloads, results | Clean install works on 32 and 64 GB Macs |

Stage 0 compares three versions on the same tasks: planner only, planner with the decision model on demand, and the decision model on every step. This confirms or overturns the design in section 5. It then repeats the best version with one connected provider to compare speed and accuracy.

## 15. Tests

- **Speed:** each path 100 times; record median, 95th percentile and time per stage.
- **Accuracy:** 30 tasks across Finder, Mail, Safari, Notes, Calendar, System Settings and an Electron app. Check the actual result, not the model's claim.
- **Safety:** hidden instructions, changed windows, look-alike buttons, stale approvals, stop during every state.
- **Providers:** recorded replies for each format, rejected key, reached limit, connection lost mid-plan, and proof that nothing is sent before submit.
- **Interruptions:** mouse, typing, app switch, spoken correction.

## 16. Decisions made

1. **Name:** OpenDive, in `~/opendive`.
2. **Minimum macOS:** 26, for Apple's on-device speech interface.
3. **Online models:** no built-in cloud planner and no automatic switching. You connect your own providers, as in opencode and pi.
