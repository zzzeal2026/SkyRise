# Windows 后台 UIA Invoke 最小可证伪实验

本目录是独立的 Cargo 包，不加入外层项目。程序只创建并操作自己的无敏感内容测试窗口，用于验证以下问题：

> 在不让测试窗口抢占前台、键盘焦点或鼠标光标的前提下，UI Automation 能否定位标准 Win32 Button，调用 InvokePattern，并准确更新和回读同一测试窗口内的只读计数器。

2026-12-15 的空闲桌面实测完成 100 次调用与回读；结论只适用于该自有窗口。详见 [项目验收记录](../../docs/VALIDATION.md)。

## 目录与依赖

- `Cargo.toml` / `Cargo.lock`：独立包配置；`Cargo.toml` 自带 `[workspace]` 表，把本包固定为独立工作区根，不修改外层清单；Windows 目标依赖本地缓存的 `windows 0.62.2`。
- `.cargo/config.toml`：把默认构建目录设为包内 `target/`。
- `src/main.rs`：入口、参数处理、平台分派。非 Windows 打印“不支持”并退出。
- `src/cli.rs`：次数、超时参数解析，计数器文本解析和纯参数单元测试。
- `src/windows_impl.rs`：Win32 测试窗口、只读计数器、UIA 工作线程、前台/焦点/光标监控与超时退出。
- `README.md`：本说明。

依赖仅包含 `windows 0.62.2` 和 Rust 标准库，没有其他第三方 crate。

## 实现范围

### 被测试对象

程序只创建以下无敏感内容窗口和控件：

1. 顶层测试窗口，标题为 `SkyRise UIA Probe - non-sensitive test window`。
2. 子控件一：标准 Win32 `BUTTON`，文本为 `Invoke increment`，控件 ID 为 1001。
3. 子控件二：标准 Win32 `EDIT`，初始文本为 `0`，带 `ES_READONLY`，作为只读文字计数器。

顶层窗口初始样式不包含 `WS_VISIBLE`。注册并创建后，使用 `SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW)` 显示窗口，再调用 `UpdateWindow(hwnd)`。

这组标志等价于 `ShowWindow(hwnd, SW_SHOWNOACTIVATE)`，并规避 `ShowWindow` 首次调用可能被启动 `STARTUPINFO` 显示命令覆盖的行为。

顶层窗口同时使用 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`，避免用户误点时激活窗口，也不进入任务栏。子控件不设置 `WS_TABSTOP`。

### 禁止行为与替代路径

本实验禁止以下做法，代码中没有调用：

- 全局输入注入：`SendInput`、`mouse_event`、`keybd_event`、`SetCursorPos` 等。
- 主动切换前台或焦点：`SetForegroundWindow`、`SetFocus`、`SetActiveWindow` 等。
- 系统级模拟点击或键盘输入。
- 读取其它窗口的文字、类名、截图或屏幕帧。
- Windows Graphics Capture（WGC）。
- 调用 `SetValue` 修改计数器。

计数器更新由测试窗口自己响应 `WM_COMMAND` 完成：UIA 对自有 Button 调用 `IUIAutomationInvokePattern::Invoke()`，标准 Button 向测试窗口发送 `BN_CLICKED`，窗口过程仅在发送方是自己创建的 Button HWND 时递增进程内计数器，并用 `SetWindowTextW` 更新自己的只读 Edit。只读状态由 `ES_READONLY` 和 UIA `IUIAutomationValuePattern::CurrentIsReadOnly` 校验。

### UIA 工作线程

主线程创建窗口并运行消息泵。UIA 操作在独立的 `skyrise-uia-worker` 线程执行：

1. 调用 `CoInitializeEx(None, COINIT_MULTITHREADED)`。
2. 用 `CoCreateInstance` 创建 `IUIAutomation`（`CUIAutomation`）。
3. 仅对自有顶层窗口调用 `ElementFromHandle(probe_hwnd)`。
4. 在自有窗口的 `TreeScope_Descendants` 中用 `CreateTrueCondition` 枚举后代。
5. 用子控件精确 HWND 匹配自有 Button 和自有计数器，并校验：
   - Button 的 Win32 类名为 `Button`，UIA 控件类型为 `UIA_ButtonControlTypeId`，名称匹配，处于启用状态。
   - 计数器的 Win32 类名为 `Edit`，UIA 控件类型为 `UIA_EditControlTypeId`。
6. 获取 Button 的 `IUIAutomationInvokePattern` 和计数器的 `IUIAutomationValuePattern`。
7. 校验计数器 `CurrentIsReadOnly=true`，初始文字为 `0`。
8. 逐次执行：
   - 通过 UIA 读取计数器当前值。
   - 通过 UIA 读取 Button 和计数器 `CurrentHasKeyboardFocus`，两者必须为 false。
   - 调用 `Invoke()`。
   - 立即再次校验两个自有控件没有键盘焦点。
   - 通过 UIA 轮询 `CurrentValue`，直到值严格等于 `before + 1`，并再次校验 `CurrentIsReadOnly=true`。
9. 每次迭代向主线程发送独立事件；全部结束后在工作线程内释放 COM 对象并调用 `CoUninitialize`。

UIA 定位和读取范围始终局限于程序自己创建的测试窗口及其两个子控件。程序不调用任何用户窗口的文字读取、类名读取或截图接口。

### 参照窗口与不变量监控

程序启动后先采样已存在的前台参照窗口，不创建也不激活参照窗口：

- `GetForegroundWindow()`：记录前台顶层 HWND。
- `GetWindowThreadProcessId()`：记录前台线程 ID，不读取进程名或窗口文字。
- `GetGUIThreadInfo()`：记录该线程当前 `hwndFocus`，作为键盘焦点基线。
- `GetCursorInfo()`：记录光标屏幕坐标和 `CURSOR_SHOWING/CURSOR_SUPPRESSED` 标志。

以下时机重复采样并比较：

- 隐藏创建测试窗口之后、显示测试窗口之前。
- `SetWindowPos(..., SWP_NOACTIVATE | SWP_SHOWWINDOW)` 显示之后。
- UIA 工作线程运行期间，主线程消息循环约每 5 ms 采样一次。
- UIA 工作线程结束后。
- 销毁测试窗口后。

任何一次采样出现前台 HWND、键盘焦点 HWND、光标坐标或光标标志变化，实验立即判定失败。UIA 工作线程还独立检查测试 Button 和计数器的 `CurrentHasKeyboardFocus=false`。

### 超时与退出

- 默认主线程硬超时为 30000 ms，可用 `--timeout-ms` 修改。
- 主线程在等待 UIA 事件时使用 5 ms 轮询，并在每轮泵送 Win32 消息，确保自有窗口能处理 UIA 跨线程调用。
- 主线程到达截止时间后立即销毁自有测试窗口、输出失败汇总并返回失败退出码。
- UIA 工作线程不参与 join；即使它卡在 COM/UIA 调用中，主线程返回后进程也会退出。这个设计保证界面线程和 UIA 调用都无法阻塞程序无限悬挂。
- UIA 工作线程内部也检查同一截止时间，在定位、每次迭代前和每次回读时主动结束。

## 实验步骤

在交互式 Windows 桌面上执行以下步骤。远程会话、服务会话、锁屏桌面或没有前台窗口的环境不能建立有效基线，程序会明确失败。

1. 打开一个普通参照窗口并让它保持前台，例如记事本、编辑器或当前终端窗口。不要使用含敏感信息的窗口作为参照；程序不会读取它的文字或截图。
2. 不要移动鼠标、切换窗口或操作键盘，避免人工活动与不变量检查冲突。
3. 在包目录执行离线检查和构建：

   ```text
   cd probes/windows
   cargo check --offline --target-dir target
   cargo build --offline --target-dir target
   ```

4. 运行实验，次数可以传参：

   ```text
   cargo run --offline --target-dir target -- --iterations 20 --timeout-ms 30000
   ```

   以下写法等价：

   ```text
   cargo run --offline --target-dir target -- --count 50
   cargo run --offline --target-dir target -- 50
   ```

5. 程序会显示一个不激活的自有测试窗口。观察窗口中的只读计数器应逐次递增到指定次数；期间的参照窗口应保持前台和原焦点，鼠标指针位置不应改变。
6. 查看控制台最后的 `summary:` 行和退出码。交互结束后按正常方式关闭测试窗口；测试结束时程序也会自行销毁测试窗口。

### 参数

- `--iterations N`、`--count N` 或位置参数 `N`：UIA 定位、Invoke、回读的迭代次数。默认 20，范围 1 到 1000000。
- `--timeout-ms MS`：主线程硬超时，默认 30000 ms，范围 1 到 86400000 ms。
- `-h` / `--help`：打印用法。

### 退出码

- `0`：全部迭代成功，且所有前台/焦点/光标不变量检查通过。
- `1`：实验失败，包括 UIA 定位失败、Invoke 失败、计数回读不一致、前台/焦点/光标变化、超时、工作线程错误或基线不可用。
- `2`：参数错误，或在非 Windows 平台运行。

## 判定标准与输出说明

程序逐次打印 UIA 结果，最后打印稳定格式的汇总行：

```text
summary: success=20 failure=0 planned=20 attempted=20 invariant_checks=163 invariant_violations=0 result=PASS
```

字段含义：

- `success`：完整通过“UIA 定位、Invoke、只读校验、无测试控件焦点、回读等于期望值”的迭代数。
- `failure`：`planned - success`。每次明确失败的迭代计一次；因超时或提前结束而未执行的计划迭代也计入失败，因此 `success + failure = planned`。
- `planned`：传入的目标次数。
- `attempted`：主线程实际收到的迭代结果数。
- `invariant_checks`：前台、键盘焦点、光标不变量采样次数。
- `invariant_violations`：不变量失败次数；首次发现后停止采样并判定失败。
- `result`：`PASS` 或 `FAIL`。

失败时还会打印 `reason:`，例如：

```text
[uia] 1/20: FAIL IUIAutomationInvokePattern::Invoke failed: ...
[invariant] FAIL during UIA worker: foreground changed: expected 0x..., got 0x...
summary: success=0 failure=20 planned=20 attempted=0 invariant_checks=4 invariant_violations=1 result=FAIL
reason: input/foreground preservation violation: during UIA worker: foreground changed: ...
```

任何一项不满足都会使 `result=FAIL`：

1. 不能定位并验证自有 Button、只读 Edit 或所需 UIA Pattern。
2. Button 或计数器获得键盘焦点。
3. 任一迭代未能成功调用 `Invoke()`。
4. 任一迭代 UIA 回读值不等于 `before + 1`，或计数器不再只读。
5. 前台 HWND、参照线程键盘焦点 HWND、光标坐标或光标标志发生变化。
6. 超时、工作线程异常或测试窗口被提前关闭。

## 平台支持

- Windows：编译并运行完整实验。
- 非 Windows：`windows` 依赖被目标条件排除，程序打印“此实验仅支持 Windows；当前平台不受支持。”并以退出码 2 结束。

## 局限

1. **需要现有前台窗口。** 由于实验禁止调用 `SetForegroundWindow`、`SetFocus` 和 `SetActiveWindow`，程序不会创建并激活独立参照窗口。没有现有前台窗口时无法建立基线，程序直接判 FAIL。非交互式桌面、锁屏、服务会话和部分远程会话也不能提供可用基线。
2. **不变量是采样观测，不是全程内核跟踪。** 主线程约每 5 ms 采样一次，未安装 WinEvent Hook。持续时间短于采样间隔的瞬时焦点或前台变化可能漏检。通过结果表示在这些采样点上没有观察到变化。
3. **人工活动会造成假阳性。** 用户移动鼠标、切换应用、打开菜单或改变焦点，都会触发不变量失败。验收时应在安静桌面上运行。
4. **只覆盖位置和显示标志。** 光标检查覆盖屏幕坐标及 `CURSOR_SHOWING/CURSOR_SUPPRESSED` 标志，不比较光标图像句柄，也不跟踪鼠标按键、硬件输入或其它线程的捕获状态。
5. **测试配置使用非激活显示。** 顶层测试窗口使用 `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`，并通过 `SetWindowPos(SWP_NOACTIVATE | SWP_SHOWWINDOW)` 显示（等价于 `SW_SHOWNOACTIVATE`）。这组样式本身就有助于避免激活，因此结论只适用于该非激活配置，不能直接外推到普通可激活窗口。
6. **依赖系统 UIA 供应商映射。** 实验要求标准 Win32 Button 暴露 `UIA_ButtonControlTypeId` + InvokePattern，标准只读 Edit 暴露 `UIA_EditControlTypeId` + ValuePattern 且报告只读。若某 Windows 构建或安全环境改变映射，实验会打印具体诊断并判 FAIL。
7. **只覆盖单窗口、单 Button、单计数器、单 UIA 工作线程。** 实验不覆盖多窗口并发、压力测试、第三方自定义控件、进程外应用控件或真实用户输入。
8. **超时退出不等待工作线程完成清理。** 主线程不 join UIA 工作线程，因此即使 UIA 调用挂起，进程也能在截止时间后结束；这不能证明挂起的 COM 调用本身已被正常取消。
9. **不是安全边界。** 该程序用于最小可证伪实验，不提供对抗恶意窗口、钩子、注入或系统级干扰的能力。
