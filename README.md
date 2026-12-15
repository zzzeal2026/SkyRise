# SkyRise

Point at two nodes and say where to move the first one. Change your mind mid-command, preview the result, then confirm. SkyRise is a local-first Windows prototype with Mandarin speech recognition, optional DeepSeek Flash planning, and read-only highlighting in other apps.

**指着两个节点说“把这个放到那个右边”，再说“等等，放下面”。** SkyRise 根据你说出“这个”和“那个”时的鼠标位置选择节点。你可以在模型回复前改口或停止，确认后才会改变布局。默认使用本地规则，不需要账户。可选 [DeepSeek Flash](https://api-docs.deepseek.com/zh-cn/)。

![SkyRise 内置画布上的移动预览](docs/preview.png)

## 先试这三个操作

1. **先看一遍回放。** 点击“重播指向”。模拟指针先后指向「离线评估」「模型训练」「数据准备」。即使转写最后才到，虚线仍在模型训练右侧。点击“下面”改变预览，点“确认移动”才写入。按 Esc 取消，Ctrl+Z 撤销。
2. **换一条真实指令。** 依次点击两个节点以更换对象。右上角选择“Flash · 本机 CLI”，输入“放右边，等等，改到下方”，点击“预览移动”。也可以使用本地规则或官方 API。快捷方向按钮和重播始终走本地路径。
3. **在另一个窗口里找按钮。** 并排打开目标应用，点“窗口指引”，输入可见按钮名称，开始后 3 秒内把鼠标移到目标窗口。唯一匹配时显示临时边框。多个候选或窗口移动时不猜测。图标控件可能使用与可见提示不同的辅助功能名称。

**现在能写入的只有自带画布。** 其他应用只支持按名称标注。没有全桌面视频采集、后台自动点击或通用代操作。关闭窗口会清空画布、历史和本轮指令。

## 启动与构建

- 便携版：解压构建生成的 Windows x64 ZIP，双击 `skyrise.exe`。两个辅助程序保留在同一目录。只需要文字画布时可单独运行主程序。压缩包未签名。
- Windows 源码构建：安装 Rust MSVC 工具链、Visual Studio C++ 构建工具、Windows SDK、WebView2 Runtime 和 Python 3.10+。语音和指引使用系统 .NET Framework 4.x 自带的 C# 编译器。语音识别需要 Windows 桌面 zh-CN 识别器，自测还需要中文合成语音。

```bat
py -X utf8 tools/build.py
```

构建脚本将 `dist/skyrise.exe`、`dist/skyrise-voice.exe`、`dist/skyrise-guide.exe`、快速上手说明与许可证打成便携包。`--verify` 会打开隔离的非激活 WinForms 测试窗并使用合成音频，`--offline` 仅使用 Cargo 已有缓存。

开发调试可运行 `cargo run --locked -- --serve 0`，在浏览器打开控制台给出的回环地址。调试版只在可执行文件同目录查找两个辅助程序。桌面与浏览器使用相同的内嵌前端，无需前端构建服务。应用仅监听 `127.0.0.1`，请勿将本地接口通过反向代理暴露到网络。

## 模型与语音

| 方式 | 启用条件 | 发往外部的数据 |
| --- | --- | --- |
| 本地规则（默认） | 无 | 无。解析“放到左边”“等等，改到下方”等限定口令。 |
| Flash · 本机 CLI | 已配置可路由 `deepseek-flash` 的 Codex CLI。非默认安装可用 `SKYRISE_CODEX_EXE` 指定可信的原生程序绝对路径。 | 指令、固定节点字典和绑定 ID 交给当前 CLI 配置的服务商；CLI 可能附带其系统上下文。 |
| Flash · 官方 API | 启动前在进程环境设置 `DEEPSEEK_API_KEY`，请不要把密钥存入仓库。 | 同样的动作规划请求，通过 HTTPS 发送到 DeepSeek。 |

CLI 模式需要你自己的服务商支持该模型名。检测到可执行文件不代表服务商可用。两条模型路径可能产生费用；失败不会静默切换到其他模型。模型只可返回绑定对象的四向移动或追问，不能选择程序、控制鼠标、执行脚本或自行确认。

点击“中文语音”后才启用麦克风，一次最多 12 秒，识别一句即停。等状态提示后，在说“这个”和“那个”的同时分别将鼠标停在两个节点上，无需点击。也可说“放下面”调整当前一对节点。词时间缺失或指代不明时请重新指选。语音在本机识别；仅当选择 Flash 时，将识别文本交给模型。本版不支持持续监听或跨句自动打断。

## 结构与验证

- [时序引擎](src/engine.rs)：以音频时间区间计算指向的有效覆盖率，处理改口、停止和版本变化。[9 个合成时序样例](fixtures/point-and-correct.json) 可脱离桌面重放。
- [会话层](src/session.rs)：一条新指令替换旧请求；确认凭据限制到当前页面、序号、画布版本和唯一计划，120 秒有效，使用一次即作废。模型请求不持有会话锁。
- [语音](voice/README.md)、[只读指引](guide/README.md)、[独立 UIA 计数器探针](probes/windows/README.md)。后者只操作自己的测试窗口，不随主程序启动。
- [验证记录与复现命令](docs/VALIDATION.md) · [测试原始汇总](docs/results-2026-12-15.json) · [初始设计提案](docs/RFC-0001.md)

开源许可：[Apache-2.0](LICENSE)。SkyRise 是独立项目，未使用 Skydive 私有模型或代码。
