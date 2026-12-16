# SkyRise Window Guide

SkyRise 的 Windows 控件定位、实时感知与受控执行模块。`--find` 保留单次只读定位并绘制 3 秒标注；`--watch` 在用户选择窗口后持续观察一个控件，并仅在宿主发送明确确认命令后执行一次 UIA Toggle。模块不移动光标、不切换前台窗口、不设置焦点、不模拟键鼠输入。

## 文件

- `guide/WindowGuide.cs`：`--find`、`--selftest` 与共享窗口筛选、UIA 类型映射和标注绘制。
- `guide/Monitor.cs`：`--watch`、实时观察、持久高亮、受控 Toggle 与 `--watch-selftest`。
- `guide/build.py`：使用 .NET Framework 4.x 内置 `csc.exe` 和 GAC 的 `UIAutomationClient`、`UIAutomationTypes`、`WindowsBase` 编译两个源文件。
- `guide/README.md`：本说明。
- `dist/skyrise-guide.exe`：编译产物。

## 构建

```bat
py -X utf8 guide/build.py
```

可选构建后自检（测试窗仅属于本程序，使用非激活样式）：

```bat
py -X utf8 guide/build.py --selftest
py -X utf8 guide/build.py --watch-selftest
py -X utf8 guide/build.py --selftest --watch-selftest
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

## `--watch` 调用协议

宿主以子进程启动 `dist/skyrise-guide.exe --watch`，设置 `SKYRISE_HOST_PID`，并将目标控件名作为 stdin 第一行传入纯 UTF-8 无 BOM 文本（去除首尾空白后 1–60 个字符）。后续命令为 ASCII 行：`toggle <rev>` 或 `stop`。stdin EOF 立即结束会话。

1. 进程启动后立即输出第一行 `{"state":"selecting","rev":0}`，随后读取控件名。
2. 收到控件名后等待 3000 ms，让用户把鼠标悬停在目标窗口内。到时单次调用 `FindController` 的同一套窗口筛选逻辑：使用 `GetCursorPos`、`WindowFromPoint` 和根窗口解析，排除桌面、任务栏、隐藏/最小化窗口、本进程和 `SKYRISE_HOST_PID` 指向的宿主进程。
3. 捕获成功后绑定固定的根 HWND 和 PID，后续轮询不再读取鼠标位置，也不重新选窗。所选窗口无效时输出 `unsupported` 并退出。
4. 在独立 MTA 线程中按约 8 Hz 轮询该窗口的 UIA 子树，使用与原 `--find` 相同的六类控件、可见、非密码、精确优先/唯一子串匹配规则。候选只来自绑定的根窗口。
5. 持续约 60 秒；收到 `stop`、stdin EOF、原窗口关闭/隐藏/最小化、PID 变化或连续 UIA 失败时停止并退出。

### stdout 协议

stdout 每行一条 ASCII JSON，写入后立即 flush。字段仅限 `state`、`rev`、`kind`、`checked`、`canToggle`，不包含窗口标题、控件名称、控件内容、截图或坐标。

- 就绪与心跳：`{"state":"selecting","rev":0}`；之后每约 1 秒重复当前行作为心跳，心跳保持 `rev` 不变。
- 唯一命中：`{"state":"found","rev":2,"kind":"checkbox","checked":true,"canToggle":true}`。`kind` 取 `button`、`menu`、`tab`、`checkbox`、`radio`、`link`。
- 非 `checkbox` 控件固定输出 `checked:null` 与 `canToggle:false`。
- 其他观察状态：`missing`、`ambiguous`、`unsupported`、`error`、`ended`，格式为 `{"state":"missing","rev":2}`。
- 确认执行结果：`{"state":"applied","rev":3,"kind":"checkbox","checked":false,"canToggle":false}`，或 `stale`、`unknown`、`error` 后退出。
- `rev` 从 `selecting` 的 `0` 开始，目标、状态、开关值、启用状态、身份或位置变化时严格递增；心跳与重复观察不递增。

### 观察、高亮与写入约束

- 观察阶段只读取 UIA 的控件类型、名称（用于匹配，不输出）、包围矩形、可见/非密码条件、启用状态、RuntimeId 以及 CheckBox 的 ToggleState。不读取 `ValuePattern`、`TextPattern` 或文档内容。
- 唯一命中时显示一个持续存在的鼠标穿透分层窗口，位置贴合控件并按显示器 DPI 缩放。控件或窗口移动时更新同一窗口的位图和位置；`missing` 或 `ambiguous` 时只隐藏一次。窗口样式包含 `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST` 与 `HTTRANSPARENT`。
- 只有完整名称唯一、控件中心未被其他窗口遮挡、可见、启用、具有稳定非空 RuntimeId 且支持 UIA `TogglePattern` 的标准 `CheckBox` 才输出 `canToggle:true`。不会自动写入；所有 Toggle 必须由宿主发送当前 `toggle <rev>` 触发。
- 收到 `toggle <rev>` 后先停止观察线程，再在独立 MTA 线程重新查询原窗口，核对 HWND、PID、唯一匹配、控件 RuntimeId、控件与窗口位置、启用状态、原 ToggleState 和请求 `rev`。任一项不满足即输出 `stale`，不调用 Toggle。
- 核对通过后只调用一次 `TogglePattern.Toggle()`，随后回读 ToggleState；成功输出 `applied`，调用后无法确认结果时输出 `unknown`。无论回读结果如何都不会盲目重试 Toggle。全流程不调用 `SetForegroundWindow`、`SetFocus`、`InvokePattern`、键鼠模拟或全局输入。
- `stop` 或 stdin EOF 会先销毁高亮窗口，再停止后台线程并退出。正常会话退出码为 `0`；输入/协议/内部错误退出码为 `1`。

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

## `--watch-selftest`

`--watch-selftest` 是独立自检，不调用 `GetCursorPos`、`WindowFromPoint` 或桌面 UIA 根，只读取本进程创建的无激活 WinForms 测试窗（`WS_EX_NOACTIVATE`、`ShowWithoutActivation`）。

- 使用与 `--watch` 相同的 MTA UIA 观察器，验证唯一 CheckBox 的捕获、`TogglePattern`、原始 ToggleState、RuntimeId、`canToggle` 与相对于自身控件的屏幕定位。
- 使用同一个 `WatchOverlay` 验证高亮显示、鼠标穿透/不激活扩展样式、原生窗口矩形定位、移动控件与移动测试窗后的更新、隐藏控件时的 `missing`、重名时的 `ambiguous` 以及禁用状态下的 `canToggle:false`。
- 用同一 `UiaWatchToggle` 先传入旧 `rev`，再模拟确认前控件已经移动，确认均返回 `stale` 且不调用 Toggle；再传入当前 `rev`，确认只触发一次 Toggle、控件选中状态变化一次且 UIA 回读为 On。
- 销毁高亮窗口并确认原生 HWND 已不存在。整体看门狗超时为 15 秒，超时以退出码 `1` 退出。
- 全部通过时 stdout 只有 `watch-selftest-ok\n`，退出码为 `0`；失败时输出 `watch-selftest-fail\n` 且退出码非零。

## 限制与验收

- 跟踪模式根据控件中心做遮挡判断。中心被其他窗口遮挡时隐藏标注，重新可见后需要重新预览。每轮查询的 125 ms 间隔是调度目标，实际频率取决于 UIA 提供程序。首次定位超过 5.5 秒，或随后 2.5 秒没有新观察时停止跟踪；进程心跳不算新观察。

- 仅支持 UIA 暴露为上述六类标准控件的元素；自绘控件、画布内部元素和重复同名控件会返回 `missing` 或 `ambiguous`。
- `--find` 的标注仅在搜索快照有效时显示，显示期间不追随移动；`--watch` 按约 8 Hz 重新读取 UIA 矩形，控件或窗口移动后更新同一个分层窗口。
- 标准 UIA 提供程序若将 CheckBox 报告为 `ToggleState.Indeterminate`，`checked` 输出 `null`，`canToggle` 固定为 `false`。只有连续两次观察到同一可见、已启用的身份，且当前值是明确的勾选或未勾选，才允许预览切换。控件消失、重名或提供程序超时都会取消旧预览。
- 自测范围为专用测试窗。第三方应用的控件覆盖、穿透行为、多屏 DPI、实际悬停选窗与 60 秒会话仍需在目标机器上人工验收。
