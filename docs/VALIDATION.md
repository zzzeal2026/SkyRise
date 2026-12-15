# SkyRise 0.1 验收记录 · 2026-12-15

环境：Windows 11 x64。以下为 0.1 开发阶段的小样本验收，延迟、模型问答和后台控件采样来自定名前的原型，不能据此推断真实用户正确率或第三方应用兼容性。参见[机器可读记录](results-2026-12-15.json)。

## 结果

- 主项目：`cargo test --locked --offline` 通过 44 个库测试、12 个集成测试；另有两个需要主动开启的联网入口。`cargo clippy --offline --locked --all-targets -- -D warnings` 通过。独立 UIA 探针另有 4 个测试通过。
- Windows：`--smoke-desktop` 在隐藏的 WebView2 中检查了实际预览、确认和撤销。隔离 Chromium 在 1280×820、390×844 下通过启动、改口、停止、迟到回放、歧义、撤销与防溢出检查。
- 本地交互：在 1190×790、关闭动画的隔离 Chromium 中预热 5 轮，再测 100 轮。点击到右侧预览 DOM 状态可见并经过下一帧的 P50/P95 为 19.8/30.0 ms；点击停止到预览隐藏、确认按钮禁用并经过下一帧为 10.2/10.7 ms。此处未测光子延迟、语音结束延迟、云请求停止或后台执行完成耗时。
- 中文语音：14 条离线 TTS WAV 识别通过；添加 500 ms 前导静音后，两个指代的位置也相应后移。使用固定 A → B → C 轨迹和识别器给出的两个时间区间，分别通过本地和 Flash 路径生成 A → B 右侧的计划，两次确认只接受第一次。未开启用户的麦克风。
- Windows 指引：隔离 WinForms 测试窗使用真实 UIA 采集一次快照，核验 9 种匹配、歧义和过滤结果，并在测试按钮上执行短时标注、销毁。未在第三方窗口读取内容或做兼容性实测。
- 后台控件：前几次因光标移动而提前停止（分别完成 0、0、5 次）。在输入空闲后自建的非激活 Win32 窗口完成 100/100 次 Invoke + 回读，1274 次采样未观察到焦点、前台或光标变化。该结果不覆盖普通应用、并发人工移动、屏幕取帧或采样间隙。

## DeepSeek Flash

模型调用显式指定 `deepseek-flash`，通过本机既有 CLI 配置，使用固定的[八条用例](../fixtures/flash-eval.json)，每条启动一个进程。最终一轮 8/8 正确，其中 5 条给出目标方向，3 条明确追问。单次 5.653–6.902 秒，中位数 6.409 秒，包含 CLI 启动和服务端等待。没有单独的 DeepSeek API 密钥，本次未实测官方 HTTP 通道；其请求构造与结果校验有离线测试。

| 用例 | 预期 | 实际 | 耗时 (ms) |
| --- | --- | --- | ---: |
| right | right | right | 6705 |
| correct | below | below | 6902 |
| reverse | left | left | 6384 |
| above | above | above | 5653 |
| negation | right | right | 6433 |
| ambiguous | clarify | clarify | 6238 |
| wrong-target | clarify | clarify | 5980 |
| cancel | clarify | clarify | 6710 |

早期联调中，模型曾把一次明确的双指代语音判为需要追问。补充“这个/那个已由本机绑定”的提示后，重测通过。评测只接受严格的 `{"action":"clarify"}` 作为追问，超时、越权动作、解析错误和拒答均记为失败。结果具有随机性，不能用作持续正确率保证。

## 复现

先执行 `py -X utf8 tools/build.py --verify`。浏览器测试需要 Node、可通过 `require('playwright')` 加载的 Playwright，以及本机 Chrome 或 Playwright Chromium。可选 `NODE_PATH` 与 `CHROME_PATH` 指定安装位置。

```bat
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --manifest-path probes/windows/Cargo.toml
node tools/ui-test.cjs dist/skyrise.exe
node tools/latency.cjs dist/skyrise.exe
py -X utf8 tools/voice-flow.py
```

以下命令需要**主动选择**，会将合成指令发送至已配置的模型服务，可能计费。模型评测选择 `SKYRISE_EVAL_BACKEND=api` 时改走官方接口；默认 `cli`。语音联合测试的 `--flash` 只使用 CLI。

```bat
cargo test --locked --test model_eval -- --ignored --nocapture
py -X utf8 tools/voice-flow.py --flash
```

单独复测后台控件时，请保持前台窗口、焦点和鼠标静止。测试只调用自身创建的标准按钮，不注入输入：

```bat
cargo run --locked --manifest-path probes/windows/Cargo.toml -- --iterations 100 --timeout-ms 14000
```
