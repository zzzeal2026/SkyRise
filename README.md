# SkyRise

**English** · [简体中文](README.zh-CN.md)

**SkyRise is an open-source Windows desktop assistant inspired by [OpenAI Skydive](https://openai.com/index/meet-skydive/).**

Point at two nodes on the built-in canvas and say where the first should go. You can revise the move before you confirm. Here’s an example, translated from Mandarin:

> “Move **this** to the right of **that**.”
>
> “Wait. Put it underneath.”

What if your pointer has already moved to a third object by the time the transcript arrives? SkyRise matches “this” and “that” to **the nodes under your pointer when you said each word**. The dashed outline shows the proposed move. Nothing moves until you confirm.

![SkyRise previews moving Evaluation to the right of Training. The original node stays in place until confirmation.](docs/preview.png)

## How it compares with OpenAI Skydive

[Skydive in ChatGPT](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) can guide you through an app or act on your behalf. SkyRise 0.1 explores two parts of that experience on Windows:

- **In the built-in canvas**, point, speak or type, revise the preview, then confirm or undo a move.
- **In other Windows apps**, find a control by name and highlight it for three seconds. The guide is read-only. It never clicks or types, and it doesn't stream your desktop.

SkyRise is an independent project, unaffiliated with OpenAI. The interface is in Simplified Chinese. Voice input supports a fixed set of Mandarin commands. **The replay below needs no microphone, account or API key.**

## Try the replay

For the canvas alone, use Windows 10 or 11 x64 with the Rust MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK and WebView2 Runtime. From the repository root, run:

```bat
cargo run --locked
```

1. Click **重播指向** (Replay) at the top right of the canvas. This silent demo takes about three seconds. Watch the pointer visit Evaluation, Training and then Dataset. The preview still places Evaluation to the **right of Training**.
2. Click **下面** (Below) to change the preview. Press **Esc** to cancel, or click **确认移动** (Confirm move) and then **撤销** (Undo).
3. To choose your own pair, click the node to move, then the reference node. Use a direction button or paste `把这个放到那个右边` into the command box and click **预览移动** (Preview move).

The canvas and its history reset when you close the app. For browser debugging, run `cargo run --locked -- --serve 0` and open the printed loopback URL. Keep the service on `127.0.0.1`.

## Build with voice and window guidance

The complete build also needs Python 3.10+ and the .NET Framework 4.x C# compiler. From the repository root:

```bat
py -X utf8 tools/build.py
```

Run `dist/skyrise.exe` or unzip `dist/SkyRise-0.1.0-windows-x64.zip`. Keep `skyrise-voice.exe` and `skyrise-guide.exe` beside the main executable. The portable build is unsigned. Add `--verify` to run the desktop, speech and guide checks, or `--offline` to use only cached Cargo dependencies.

**Mandarin voice.** Install the Windows `zh-CN` desktop recognizer. Click **中文语音** (Voice), wait for **请说指令**, then say `把这个放到那个右边`. Hover over the first node as you say `这个` (“this”) and the second as you say `那个` (“that”). To change the preview, click **中文语音** again and say `放下面` (“put it below”). Each press listens for one utterance, up to 12 seconds. If timing is missing or pointing is ambiguous, SkyRise asks you to try again. Speech self-tests use a Chinese text-to-speech voice.

**Window guide.** Put another app beside SkyRise. Click **窗口指引** (Window guide), enter a visible control's name and click **开始指引** (Start). Move the pointer into the target window within three seconds. SkyRise uses Windows UI Automation to find a unique match. Duplicate names and custom-drawn controls may prevent a match.

## Choose how commands are interpreted

| Mode | Setup | What leaves the machine |
| --- | --- | --- |
| 本地规则 · Local rules (default) | None. Handles a small set of Chinese movement commands. | Nothing. Replay and direction buttons always use this path. |
| Flash · 本机 CLI | A Codex CLI installation whose provider supports `deepseek-flash`. Set `SKYRISE_CODEX_EXE` to a trusted absolute executable path if needed. | Command text, the fixed node dictionary and selected IDs go to your CLI provider. The CLI may include its own system context. |
| Flash · 官方 API | Set `DEEPSEEK_API_KEY` in the app's environment before launch. | The same planning input goes to [DeepSeek](https://api-docs.deepseek.com/) over HTTPS. |

Speech recognition and window lookup run locally. Flash receives no audio or window contents from SkyRise. Both Flash options may incur charges. A failed request never silently switches providers. The model can propose one of four directions or ask for clarification; only you can confirm a move.

## Under the hood

The [timing engine](src/engine.rs) matches each spoken reference to the node the pointer hovered over for at least 70% of the time it took to say that word. The [session layer](src/session.rs) discards superseded replies and ties each one-use confirmation to the current preview and canvas version. Confirmations expire after 120 seconds.

- [Nine replay scenarios](fixtures/point-and-correct.json) · [Flash evaluation cases](fixtures/flash-eval.json) · [Recorded results](docs/results-2026-12-15.json)
- [Validation and reproduction steps](docs/VALIDATION.md) · [Design proposal](docs/RFC-0001.md) (Chinese)
- [Speech bridge](voice/README.md) · [Window guide](guide/README.md) · [Isolated UI Automation probe](probes/windows/README.md) (Chinese)

[Apache License 2.0](LICENSE)
