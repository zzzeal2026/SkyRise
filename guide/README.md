# SkyRise Window Guide

最小化的 Windows 实际控件指引助手。它只读定位控件并绘制 3 秒标注，不点击、不输入、不切焦点、不调用 `SetForegroundWindow` 或 `SetFocus`。

## 文件

- `guide/WindowGuide.cs`：完整实现。
- `guide/build.py`：使用 .NET Framework 4.x 内置 `csc.exe` 和 GAC 的 `UIAutomationClient`、`UIAutomationTypes`、`WindowsBase` 编译。
- `guide/README.md`：本说明。
- `dist/skyrise-guide.exe`：编译产物。

## 构建

```bat
py -X utf8 guide/build.py
```

可选构建后自检（会短暂显示本程序自己的无激活测试窗）：

```bat
py -X utf8 guide/build.py --selftest
```

## `--find` 调用协议

宿主以子进程启动 `dist/skyrise-guide.exe --find`，通过标准输入写入一行 UTF-8 控件名（去除首尾空白后 1–60 个字符），不要把控件名放到命令行。

1. 进程读取并校验输入后等待 3000 ms，让用户把鼠标悬停在目标窗口内；期间不移动光标。
2. 到时用 `GetCursorPos`、`WindowFromPoint`、`GetAncestor(GA_ROOT)` 选取光标下的根窗口。桌面根、任务栏根（`Progman`、`WorkerW`、`Shell_TrayWnd`、`Shell_SecondaryTrayWnd`）、不可见/最小化/零尺寸窗口、本进程 PID、以及环境变量 `SKYRISE_HOST_PID` 指向的宿主 PID 均不接收。
3. 在独立 MTA 线程中通过 `AutomationElement.FromHandle(root)` 只遍历该窗口的 UIA 子树，条件过滤为 `Button`、`MenuItem`、`TabItem`、`CheckBox`、`RadioButton`、`Hyperlink`。先过滤可见、非密码的控件，使用 `CacheRequest` 批量获取类型、名称和矩形。不读取 `Edit`、文档、`ValuePattern`、`TextPattern` 或任何控件值。
4. 名称匹配忽略大小写并去掉首尾空白。先在所有可见、非密码、允许类型的控件中找完整名称精确匹配：唯一则 `found`，多个则 `ambiguous`；没有精确匹配时再做子串匹配：唯一则 `found`，多个则 `ambiguous`，没有则 `missing`。UIA 搜索看门狗为 5400 ms。
5. 命中后在绘制前再次确认窗口仍存在、可见、未最小化、进程 ID 与窗口矩形未变，并确认原悬停点下的根窗口仍是同一个 HWND；否则返回 `unsupported`，避免使用过期控件坐标。
6. 显示约 3000 ms 的标注后输出状态并退出。最坏耗时约 3 s + 5.4 s + 3 s，低于外层 13 s 超时。

### 输出与退出码

`--find` 的 stdout 始终只有一行 ASCII 加换行，不含识别到的文本、窗口标题、坐标或诊断信息：

| stdout | 退出码 | 含义 |
| --- | --- | --- |
| `found` | 0 | 唯一命中并完成标注 |
| `ambiguous` | 0 | 精确匹配或子串匹配存在多个同等候选 |
| `missing` | 0 | 当前窗口内没有符合条件的匹配控件 |
| `unsupported` | 0 | 光标不在可标注窗口内，或标注前目标窗口已失效/移动/被覆盖 |
| `error` | 1 | 参数或 UTF-8 输入无效、UIA 超时、渲染或内部错误 |

宿主应在进程退出后读取该行；`found` 的退出发生在 3 秒标注结束之后。

## 标注实现

- 高对比圆角空心边框：近黑外描边叠加亮黄色内描边；箭头放在目标控件外侧，并按目标显示器工作区选择上/下/左/右方向。
- 使用逐像素 Alpha 的分层窗口和 `UpdateLayeredWindow`，控件内容区域保持透明，不遮挡目标。
- `WS_EX_LAYERED | WS_EX_TRANSPARENT`、`WM_NCHITTEST -> HTTRANSPARENT`、`WS_EX_NOACTIVATE`、`WM_MOUSEACTIVATE -> MA_NOACTIVATE`、`ShowWithoutActivation` 与 `SWP_NOACTIVATE` 用于实现鼠标穿透且避免激活、抢占焦点。
- 启用 Per-Monitor V2 DPI 感知；按目标窗口所在显示器 DPI 缩放边框、圆角和箭头，并忽略 WinForms 自动 DPI 改尺寸。
- 无截图、无音频、无网络、无输入注入、无文件写入。

## `--selftest`

`--selftest` 是隔离自检，不调用 `--find`，不读取用户窗口，不调用 `GetCursorPos`、`WindowFromPoint` 或桌面 UIA 根。

- 先运行纯内存匹配检查：输入 1/60/61 字符边界、精确优先、唯一子串、歧义、未找到、可见性/密码/类型/矩形过滤、六种允许类型和大小写匹配。
- 再创建仅属于本进程的 WinForms 无激活测试窗（`WS_EX_NOACTIVATE`、`ShowWithoutActivation`），通过同一个 `UiaControlFinder` 获取一份控件快照，在自有的第一个按钮上显示约 160 ms 的测试标注，验证精确优先、唯一子串、大小写、精确歧义、子串歧义、类型过滤、隐藏控件排除和未找到。
- 自测成功 stdout 为 `selftest-ok\n` 且退出码为 `0`；失败 stdout 为 `selftest-fail\n` 且退出码非零。

## 限制与验收

- 仅支持 UIA 暴露为上述六类标准控件的元素；自绘控件、画布内部元素和重复同名控件会返回 `missing` 或 `ambiguous`。
- 目标窗口被遮挡、关闭、移动、缩放或 UIA 根不可访问时不标注。
- 控件位置在 UIA 搜索时读取，显示前以窗口未移动、仍为原目标做一致性校验；标注显示期间窗口再次移动不会实时追随。
- 自测范围为专用测试窗。第三方应用的控件覆盖、穿透行为、多屏 DPI 与持续 3 秒的实际显示仍需单独验证。
