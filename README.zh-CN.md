# SkyRise

[English](README.md) · **简体中文**

**SkyRise 是一款受 [OpenAI Skydive](https://openai.com/index/meet-skydive/) 启发的开源 Windows 桌面助手。**

在内置画布上依次指向两个节点，说出想把第一个节点移到哪里。你可以先看预览，改口后再确认。

> “把**这个**放到**那个**右边。”
>
> “等等，放下面。”

语音转成文字时，你的鼠标可能早就移到了第三个对象上。SkyRise 会回看**你说出“这个”和“那个”时分别指向了哪里**。图中的虚线框表示新位置，原节点会留在原处，等你确认。

![SkyRise 预览：虚线框显示“离线评估”将移到“模型训练”右边，原节点仍在左下角。](docs/preview.png)

## SkyRise 和 OpenAI Skydive 有什么区别？

[ChatGPT 中的 Skydive](https://help.openai.com/en/articles/20001745-using-skydive-on-your-mac) 可以在应用中指引用户，也可以代为操作。SkyRise 0.1 在 Windows 上先实现了两种交互：

- **在内置画布中移动节点。** 用鼠标指向节点的同时说出指令，也可以点选节点后输入文字。可以修改预览、取消操作，或在确认后撤销。
- **在其他 Windows 应用中寻找控件。** 输入名称，助手会给唯一匹配的控件画框，高亮 3 秒。窗口指引只读，不会点击、输入或传输桌面视频。

SkyRise 是独立开源项目，与 OpenAI 无隶属关系。当前界面为简体中文，语音支持一组固定的普通话口令。**体验下面的回放无需麦克风、账号或 API 密钥。**

## 先试一次回放

在 Windows 10 或 11 x64 上安装 Rust MSVC 工具链、Visual Studio C++ 构建工具、Windows SDK 和 WebView2 Runtime。进入仓库根目录，运行：

```bat
cargo run --locked
```

1. 点击画布右上角的**重播指向**。这段无声演示约 3 秒，模拟指针依次经过「离线评估」「模型训练」「数据准备」。尽管指针最后停在第三个节点，预览仍会把「离线评估」放到**「模型训练」右边**。
2. 点击**下面**改变预览位置。按 **Esc** 取消，或点击**确认移动**，再点**撤销**恢复布局。
3. 想换一组对象，先点要移动的节点，再点参照物。点击方向按钮，或在指令框输入 `把这个放到那个右边`，再点**预览移动**。

关闭应用后，画布和操作记录会重置。如需在浏览器中调试，运行 `cargo run --locked -- --serve 0`，打开终端输出的本机地址。请将服务保留在 `127.0.0.1`，不要转发到外网。

## 构建带语音和窗口指引的完整版本

完整构建还需要 Python 3.10+ 和 .NET Framework 4.x 自带的 C# 编译器。在仓库根目录运行：

```bat
py -X utf8 tools/build.py
```

直接运行 `dist/skyrise.exe`，或解压 `dist/SkyRise-0.1.0-windows-x64.zip`。请把 `skyrise-voice.exe` 和 `skyrise-guide.exe` 保留在主程序旁边。便携版未签名。构建时可加 `--verify` 检查桌面窗口、语音和指引功能，或加 `--offline` 仅使用已缓存的 Cargo 依赖。

**普通话指令。** 安装 Windows 桌面 `zh-CN` 语音识别器。点击**中文语音**，等界面提示「请说指令」，说 `把这个放到那个右边`。说“这个”时把鼠标停在要移动的节点上，说“那个”时移到参照物上。想改口，再点一次**中文语音**，说 `放下面`。每次只识别一句，最长 12 秒。词时间缺失或指向不明确时，助手会请你重试。语音自测另需中文语音合成组件。

**窗口指引。** 把目标应用和 SkyRise 并排打开。点击**窗口指引**，输入可见控件的名称，点击**开始指引**，在 3 秒内把鼠标移到目标窗口上。SkyRise 通过 Windows UI Automation 查找唯一匹配项。重名控件和自绘界面可能无法准确定位。

## 选择指令解析方式

| 方式 | 启用条件 | 发往外部的数据 |
| --- | --- | --- |
| 本地规则（默认） | 无需配置，支持一组常用中文移动口令。 | 无。重播和方向按钮始终在本机处理。 |
| Flash · 本机 CLI | 已安装 Codex CLI，且服务商支持 `deepseek-flash`。必要时用 `SKYRISE_CODEX_EXE` 指定可信程序的绝对路径。 | 指令文本、固定节点字典和选中对象的 ID 会发给 CLI 配置的服务商。CLI 可能附带自己的系统上下文。 |
| Flash · 官方 API | 启动前在应用的运行环境里设置 `DEEPSEEK_API_KEY`。 | 通过 HTTPS 把同样的规划输入发给 [DeepSeek](https://api-docs.deepseek.com/zh-cn/)。 |

语音识别和窗口查找都在本机完成。SkyRise 不会把录音或窗口内容发给 Flash。两种 Flash 方式均可能计费，请求失败时不会自动切换服务商。模型只能从四个方向中选一个或请求澄清，移动操作由你确认。

## 实现与验证

[时序引擎](src/engine.rs) 根据发音时间匹配指向。说出一个指代词时，鼠标在同一节点上的停留时间需占该词发音时长的至少 70%。[会话层](src/session.rs) 丢弃已过期的回复。每次确认只对当前预览和画布版本有效，120 秒后过期，用过一次即作废。

- [9 个时序回放场景](fixtures/point-and-correct.json) · [Flash 评测用例](fixtures/flash-eval.json) · [测试结果](docs/results-2026-12-15.json)
- [验收记录与复现命令](docs/VALIDATION.md) · [初始设计提案](docs/RFC-0001.md)
- [语音组件](voice/README.md) · [窗口指引](guide/README.md) · [独立 UI Automation 探针](probes/windows/README.md)

[Apache-2.0 开源许可](LICENSE)
