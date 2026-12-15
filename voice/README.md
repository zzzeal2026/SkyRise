# SkyRise 本地中文听写辅助进程

`skyrise-voice.exe` 是 SkyRise 的 Windows 本地中文命令听写辅助进程。它通过 .NET Framework 的 `System.Speech.Recognition.SpeechRecognitionEngine` 和本机已安装的 zh-CN 桌面识别器工作，输出逐行 UTF-8 JSON 事件，供宿主按原音频时间绑定「这个」「那个」。

本实现不执行键鼠操作，不访问网络，不播放音频，不读取未通过 `--wav` 显式指定的文件。编译产物放在 `dist/skyrise-voice.exe`，`dist/` 和 `*.wav` 已被项目 `.gitignore` 忽略。

## 文件列表

| 文件 | 说明 |
| --- | --- |
| `voice/SpeechBridge.cs` | 听写进程实现：参数解析、zh-CN 命令语法、识别生命周期、词时间校验、JSON 协议、超时和断管释放 |
| `voice/build.py` | 使用 .NET Framework 自带 `csc.exe` 编译；可选 `--selftest` 用本地 TTS 合成 WAV 并验证协议 |
| `voice/README.md` | 本文档 |
| `dist/skyrise-voice.exe` | 编译产物，可通过 `build.py` 重新生成 |


## SDK 与运行依赖核对

实现依据微软官方 .NET Framework 4.x API 文档核对，并使用本机 .NET Framework 4.x 自带程序集，不依赖 NuGet 包下载或 Windows SDK 安装：

- [SpeechRecognitionEngine 类](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.speechrecognitionengine?view=netframework-4.8.1)
  - 程序集：`System.Speech.dll`
  - 本机路径：`C:/Windows/Microsoft.NET/assembly/GAC_MSIL/System.Speech/v4.0_4.0.0.0__31bf3856ad364e35/System.Speech.dll`
  - 使用 `InstalledRecognizers()` 查找 zh-CN 本地桌面识别器，使用 `LoadGrammar()` 加载命令语法，使用 `RecognizeAsync(RecognizeMode.Single)` 执行单次识别。
- [SetInputToDefaultAudioDevice](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.speechrecognitionengine.setinputtodefaultaudiodevice?view=netframework-4.8.1)
  - 仅在 `--listen` 且没有 `--wav` 时调用，配置默认麦克风输入。
- [SetInputToWaveFile](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.speechrecognitionengine.setinputtowavefile?view=netframework-4.8.1)
  - 仅在显式传入 `--wav` 时调用，从指定 WAV 文件读取识别输入。
- [GrammarBuilder](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.grammarbuilder?view=netframework-4.8.1) 与 [Choices](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.choices?view=netframework-4.8.1)
  - 构建本地中文命令语法。本进程不使用 `DictationGrammar`。
- [RecognitionResult.GetAudioForWordRange](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.recognitionresult.getaudioforwordrange?view=netframework-4.8.1)
  - 获取每个独立词单元对应的 `RecognizedAudio`。
- [RecognizedAudio](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.recognizedaudio?view=netframework-4.8.1)
  - 使用 `AudioPosition` 与 `Duration` 读取词单元在识别音频中的位置和时长。
- 识别事件：[SpeechRecognized](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.speechrecognitionengine.speechrecognized?view=netframework-4.8.1)、[SpeechHypothesized](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.speechrecognitionengine.speechhypothesized?view=netframework-4.8.1)、[RecognizeCompleted](https://learn.microsoft.com/en-us/dotnet/api/system.speech.recognition.speechrecognitionengine.recognizecompleted?view=netframework-4.8.1)
  - 分别用于最终结果、可选中间假设、无匹配/取消/输入中断处理。

编译环境要求：

- Windows 桌面会话，.NET Framework 4.x。
- 本地已安装 zh-CN 桌面识别器。`--check` 会枚举识别器并试加载命令语法；缺少 zh-CN 桌面识别器时输出 `{"available":false}`。
- 编译器路径：`C:/Windows/Microsoft.NET/Framework64/v4.0.30319/csc.exe`
- 引用程序集：上述 GAC 路径中的 `System.Speech.dll`
- 运行时不需要网络服务、TTS 依赖或额外二进制文件。TTS 仅用于 `build.py --selftest` 在 `dist/` 中合成临时测试 WAV。

## 编译与自测

在仓库根目录下执行：

```bat
py -X utf8 voice/build.py
py -X utf8 voice/build.py --selftest
```

- 第一条命令编译 `voice/SpeechBridge.cs`，生成 `dist/skyrise-voice.exe`。
- `--selftest` 额外执行以下检查：
  1. 在 `dist/` 中生成临时 .NET TTS 辅助程序和 WAV，调用本机 zh-CN TTS 合成 14 条中文命令音频，不播放音频。
  2. 以 `--listen --wav <path>` 运行听写进程，验证 UTF-8 无 BOM、JSON 协议、识别文本、`mentions` 时间段和退出码。
  3. 验证仅 `--wav` 模式。
  4. 在 WAV 前加入 500 ms 静音，验证 `mentions` 相对 `ready` 的毫秒时间同步后移。
  5. 无论成功或失败，清理临时 `.cs`、`.exe` 和 `.wav`，`dist/` 最终只保留 `skyrise-voice.exe`。

## 命令行接口

| 调用方式 | 音频输入 | 行为 |
| --- | --- | --- |
| `skyrise-voice.exe` | 无 | 等价于 `--check`，只输出可用性，不配置任何音频输入 |
| `skyrise-voice.exe --check` | 无 | 检查 System.Speech、zh-CN 桌面识别器和命令语法，输出 `{"available":true}` 或 `{"available":false}`，退出码为 0 |
| `skyrise-voice.exe --listen` | 默认麦克风 | 配置 `SetInputToDefaultAudioDevice()`，输出 `ready` 后监听，识别一次即退出，`ready` 后最多计时 12,000 ms |
| `skyrise-voice.exe --listen --wav <file.wav>` | 指定 WAV 文件 | 只读打开显式指定的测试 WAV，不使用麦克风；识别一次或达到 12 秒上限后退出 |
| `skyrise-voice.exe --wav <file.wav>` | 指定 WAV 文件 | 与上一行等价的文件测试写法，不打开麦克风 |

约束与说明：

- `--listen` 和 `--wav` 的先后顺序不限。
- 只有 `--listen` 且未提供 `--wav` 时才会调用 `SetInputToDefaultAudioDevice()`。`--check`、`--wav` 和 `--listen --wav` 都不会打开麦克风。
- `--wav` 只接受以 `.wav` 结尾的路径；若文件不存在、不可读或不是可识别 WAV，返回 `error`。
- 进程只读访问显式传入的 WAV。读取 WAV 头时使用 `FileMode.Open, FileAccess.Read, FileShare.Read`；识别时由 `SetInputToWaveFile` 打开同一路径。
- 进程不读取其他用户文件、不写日志、不访问网络、不执行键鼠操作、不播放音频。
- 每次进程只识别一次；需要下一轮听写时重新启动进程。
- 参数错误、重复参数、`--check` 与其他参数混用、`--wav` 缺少路径时，输出 `error` 并以退出码 2 结束。

## stdout 协议

stdout 固定为 UTF-8 无 BOM，行结束符为 LF（`\n`），每行一个 JSON 对象，不输出其他文本。协议事件如下：

### 可用性检查

```json
{"available":true}
```

或

```json
{"available":false}
```

无参数和 `--check` 都只输出这一行，退出码为 0。`--check` 不调用任何输入配置方法，不打开麦克风，不读取 WAV。

### 识别事件

1. 开始计时：

```json
{"type":"ready"}
```

进程完成 zh-CN 识别器初始化、命令语法加载和输入配置后，在调用 `RecognizeAsync` 前输出 `ready`。宿主收到 `ready` 的时刻定义为本轮的 0 ms。

2. 可选中间假设：

```json
{"type":"partial","text":"把这个"}
```

`partial` 可发送零次或多次。连续相同文本会去重；`partial` 不包含 `mentions` 和 `confidence`。

3. 最终结果：

```json
{"type":"final","text":"把这个放到那个右边","mentions":[{"word":"这个","start":329,"end":770},{"word":"那个","start":1280,"end":1610}],"confidence":0.989}
```

- `text`：去掉空白后的识别文本。
- `mentions`：固定存在，类型为数组；无法可靠拆分或时间校验失败时为 `[]`。
- `word`：独立词单元文本，仅支持 `这个`、`那个`。
- `start`、`end`：整数毫秒，相对 `ready`；区间为左闭右开 `[start, end)`。
- `confidence`：可选数值，范围 0..1，最多三位小数；识别结果不提供有效值时省略该字段。

4. 错误：

```json
{"type":"error","message":"识别超时"}
```

正常识别流程输出 `ready` 后，以唯一一条 `final` 或 `error` 结束，随后释放资源并退出。识别器缺失、输入打开失败或参数错误时，进程可能直接输出 `error`，不先输出 `ready`；宿主应把 `error` 当作本轮终止事件。错误消息使用简短中文，可能包括：

- `命令行参数无效`
- `测试音频必须是 WAV 文件`
- `测试音频路径无效`
- `未安装中文桌面识别器`
- `无法读取测试音频`
- `无法打开麦克风`
- `无法开始语音识别`
- `识别超时`
- `音频输入中断`
- `识别已取消`
- `未识别到中文命令`
- `语音进程发生内部错误`

### 退出码

| 退出码 | 场景 |
| --- | --- |
| `0` | `--check` 完成（无论 `available` 为 true 或 false）；识别输出 `final`；宿主关闭 stdout 导致断管退出 |
| `1` | 识别器不可用、WAV/麦克风输入失败、超时、未匹配命令、输入中断或内部错误 |
| `2` | 命令行参数错误、参数组合非法、WAV 扩展名不是 `.wav` |

## 词时间与 `mentions` 计算规则

`mentions` 只使用识别器返回的独立词单元，不按文本长度切分，也不按总时长按比例估算。

1. 遍历 `RecognitionResult.Words`，只选择 `Text` 精确等于 `这个` 或 `那个` 的独立 `RecognizedWordUnit`。词被合并为更长文本时，该词不进入 `mentions`。
2. 对每个候选词调用 `result.GetAudioForWordRange(word, word)`，读取 `RecognizedAudio.AudioPosition` 和 `RecognizedAudio.Duration`。
3. WAV 模式读取显式 WAV 文件的 `fmt ` 块采样率。本机 `System.Speech` 在 `SetInputToWaveFile` 下以引擎 16 kHz 时间基准表示词时间，词位置会随源 WAV 采样率缩放；实现按 `engine.AudioFormat.SamplesPerSecond / wavSampleRate` 把词位置和时长归一到实际毫秒。WAV 头无法读取时，`mentions` 返回 `[]`。
4. 把 `result.Audio.AudioPosition`（识别短语在输入流中的起点，包含前导静音或麦克风预录偏移）加到词起点上，得到相对 `ready` 的真实音频时间。
5. 校验时间值有限、时长大于 0、位于 `result.Audio.Duration` 范围内、多个 `mentions` 单调不重叠。任意校验失败时，`mentions` 返回 `[]`。
6. 起点向下取整、终点向上取整到整数毫秒，避免缩窄实际发音区间；若取整后区间为空，终点取起点加 1 ms。

补充说明：

- 麦克风模式使用引擎输入的 16 kHz 时间基准，词时间缩放系数为 `1.0`。
- 词时间语义严格遵循“相对 `ready` 的原音频时间”，不使用转写到达时间。
- 本机实测 8 kHz、16 kHz、22.05 kHz 的 TTS WAV 能给出完整词单元和一致时间。部分 44.1 kHz / 48 kHz WAV 在 `System.Speech` 中返回的独立词单元不完整，进程会返回 `mentions: []`，不伪造时间。

## 支持的中文命令语法

语法由 `GrammarBuilder` 和 `Choices` 组合成封闭命令语法。词之间显式分元，便于得到独立词单元和准确时间戳。

### 双指代移动

- `把这个放到那个右边`
- `把这个放到那个下面`
- `把这个放到那个上面`
- `把这个放到那个左边`
- `把这个放到那个的右边`（支持可选「的」）
- `将这个放在那个上边`
- `把这个挪到那个底部`
- `把这个移到那个左方`

可组合词：

- 主语：`把`、`将`
- 指代词：`这个`、`那个`（两个位置均可）
- 动词：`放`、`移`、`移动`、`挪`、`改`
- 介词：`到`、`在`、`至`
- 可选：`的`
- 也可省略主语，例如 `这个放到那个右边`。

### 单指代移动

- `把这个放到下面`
- `把那个移到左侧`
- `这个放到右边`
- `将那个放在上方`
- 支持带或不带「的」。

### 改口与直接方向

- `放下面`
- `放到下面`
- `改到下方`
- `等等放下面`
- `等等改到下方`
- `等等放到上面`
- `往下放`
- `往右`
- `朝上移`
- `向右移`
- `向左移`
- `往上移动`
- `向下移动`
- `右移`
- `左移`
- `上移`
- `下移`
- 带 `等等` 前缀的方向表达，如 `等等往下放`、`等等向右移`。

### 四向常用位置词

| 方向 | 位置说法 |
| --- | --- |
| 右 | `右边`、`右侧`、`右面`、`右方`、`右边去`、`右侧去`、`右面去` |
| 下 | `下面`、`下边`、`下方`、`底下`、`底部`、`下面去`、`下边去`、`下方去`、`底下去` |
| 上 | `上面`、`上边`、`上方`、`顶部`、`顶上`、`上面去`、`上边去`、`上方去`、`顶部去` |
| 左 | `左边`、`左侧`、`左面`、`左方`、`左边去`、`左侧去`、`左面去` |

方向性表达还支持 `往` / `向` / `朝` 加方向词（例如 `往右`、`向左`、`朝上`、`向下`），以及后接 `放` / `移` / `移动` / `挪` / `改`。

### 停止与取消

- `停止`
- `取消`
- `停`
- `停下`
- `停一下`
- `停止操作`
- `取消操作`
- `算了`
- `不要了`
- `结束`

## 识别生命周期与资源释放

- 使用 `RecognizeMode.Single`，首次匹配后结束识别。
- `ready` 后启动 12,000 ms 看门狗。`WaitForCompletion()` 使用 `Stopwatch` 和 `ManualResetEvent.WaitOne(remaining)` 等待 `SpeechRecognized` 或 `RecognizeCompleted`；超时后调用 `RecognizeAsyncCancel()`，输出 `{"type":"error","message":"识别超时"}`，随后释放引擎。
- 无论正常识别、错误、超时、Ctrl+C、进程退出事件还是 stdout 断开，控制流都会进入 `finally`：
  1. 停止 stdout 探活线程；
  2. 取消并解除事件订阅；
  3. 调用 `RecognizeAsyncCancel()`、`UnloadAllGrammars()` 和 `Dispose()`；
  4. 释放麦克风或 WAV 输入资源。
- stdout 断管检测：仅当 stdout 是 Windows 管道时，后台线程每 100 ms 对 stdout 句柄执行 0 字节 `WriteFile` 探测；返回 `ERROR_BROKEN_PIPE` 或 `ERROR_NO_DATA` 时立即调用 `Disconnect()` 取消识别并退出，不向已关闭管道写错误行。
- `Console.CancelKeyPress` 和 `AppDomain.CurrentDomain.ProcessExit` 也调用同一 `Disconnect()` 路径。

## 测试情况

测试环境：Windows，本机 zh-CN 桌面识别器，.NET Framework 4.x 自带 `csc.exe` 与 `System.Speech.dll`，本机 .NET 中文 TTS（Huihui）。测试日期：2026-12-15。

### 已执行且通过

1. **编译**
   - `py -X utf8 voice/build.py` 成功生成 `dist/skyrise-voice.exe`。
2. **可用性检查**
   - 无参数和 `--check` 均输出原始字节 `{"available":true}\n`，无 UTF-8 BOM，stderr 为空，退出码 0。
   - 未调用任何音频输入配置方法，没有打开麦克风。
3. **本地 TTS WAV 自测**
   - `py -X utf8 voice/build.py --selftest` 生成本地 TTS WAV，14 条命令全部识别为预期 `final.text`。
   - 双指代命令示例：`{"word":"这个","start":329,"end":770}`、`{"word":"那个","start":1280,"end":1610}`，置信度 0.987–0.990。
   - 所有 `放下面`、`改到下方`、`等等放下面`、`等等改到下方`、`停止`、`取消`、`移到左侧`、`向右移`、`往上放` 均返回 `mentions: []`。
   - `--listen --wav <path>` 和仅 `--wav <path>` 两种调用均通过。
4. **相对 `ready` 的时间基准**
   - 在 TTS WAV 前加入 500 ms 静音后，两条 `mentions` 的起止时间全部精确增加 500 ms：`329→829`、`770→1270`、`1280→1780`、`1610→2110`。
   - 说明词时间正确包含前导静音偏移，没有把识别短语内部相对时间误当成 `ready` 时间。
5. **采样率归一化**
   - 8 kHz、16 kHz、22.05 kHz WAV 均得到完整词单元和一致的相对时间（例如「这个」约 330–770 ms，「那个」约 1280–1610 ms）。
   - 44.1 kHz / 48 kHz WAV 出现词单元不完整时返回 `mentions: []`。
6. **12 秒看门狗**
   - 使用不配置任何音频输入的内部验证桩复用 `RecognitionSession`：输出 `ready` 后等待 12,008 ms，`WaitForCompletion()` 返回 false，随后输出 `{"type":"error","message":"识别超时"}`，stdout 无 BOM。
   - 验证过程未打开麦克风。
7. **断管与释放**
   - 使用不配置音频输入的验证桩连接 stdout 管道，读取 `ready` 后关闭读端；约 114 ms 内触发 `Disconnect()`，`IsDisconnected=true`，进程清理后以退出码 0 结束。
8. **错误输入**
   - `--bad`、`--listen --check`、`--listen --wav` 缺少路径、重复 `--listen`：输出 `{"type":"error","message":"命令行参数无效"}`，退出码 2。
   - 非 `.wav` 路径：输出 `{"type":"error","message":"测试音频必须是 WAV 文件"}`，退出码 2。
   - 缺失或损坏 WAV：输出 `{"type":"error","message":"无法读取测试音频"}`，退出码 1。
   - 上述输出均为 UTF-8 无 BOM，stderr 为空。

### 未执行或需在集成环境验证

- **真实麦克风采集未执行**：本次离线验收只使用合成语音，没有运行 `skyrise-voice.exe --listen` 的实时麦克风路径。实现按官方文档调用 `SetInputToDefaultAudioDevice()`，并共用已验证的 12 秒看门狗、断管、取消与 `Dispose()` 路径；请在实际目标机器的 zh-CN 桌面识别器和输入设备上做一次联调。
- **未进行键鼠操作、网络请求或依赖下载**：实现和测试均未包含这些行为。

## 集成建议

- 宿主以子进程方式启动 `dist/skyrise-voice.exe`，按行读取 stdout，使用 UTF-8 无 BOM 解码；不要把 stderr 混入 JSON 流。
- 收到 `ready` 时记录单调时钟起点 `t0`。后续 `mentions.start/end` 直接加 `t0`，得到与指针事件同一时钟上的原音频区间。
- 收到 `final` 后停止本轮计时并按业务规则判断；`mentions` 为 `[]` 时要求用户重新指向或重新发起，不要从文本推断时间段。
- 如需提前中止，关闭 stdout 读端或发送 Ctrl+C；进程会取消识别并释放资源。
- `partial` 可能不出现，宿主应按可选事件处理。
- 生产模式使用 `--listen`；`--wav` 用于离线测试和回归验证。
