use std::cmp::min;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{w, IUnknown, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetSysColorBrush, UpdateWindow, COLOR_WINDOW};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
    IUIAutomationInvokePattern, IUIAutomationValuePattern, TreeScope_Descendants,
    UIA_ButtonControlTypeId, UIA_EditControlTypeId, UIA_InvokePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetCursorInfo, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsWindow,
    LoadCursorW, PeekMessageW, PostQuitMessage, RegisterClassExW, SetWindowPos, SetWindowTextW,
    TranslateMessage, UnregisterClassW, BN_CLICKED, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW,
    CURSORINFO, CW_USEDEFAULT, ES_AUTOHSCROLL, ES_CENTER, ES_READONLY, GUITHREADINFO, HICON, HMENU,
    IDC_ARROW, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_QUIT,
    WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};

use crate::cli::{parse_counter_display, Config};

const ID_BUTTON: usize = 1001;
const ID_COUNTER: usize = 1002;
const BUTTON_TEXT: &str = "Invoke increment";

static BUTTON_HWND: AtomicUsize = AtomicUsize::new(0);
static COUNTER_HWND: AtomicUsize = AtomicUsize::new(0);
static COUNTER_VALUE: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
struct RunStats {
    attempted: u32,
    successes: u32,
    invariant_checks: u32,
    invariant_violations: u32,
}

pub fn run(config: Config) -> i32 {
    println!("SkyRise Windows UIA Invoke probe");
    println!(
        "config: iterations={} timeout_ms={}",
        config.iterations, config.timeout_ms
    );
    println!("policy: only the probe's own window is inspected or operated on; no user window text or screenshots are read");

    let deadline = match Instant::now().checked_add(Duration::from_millis(config.timeout_ms)) {
        Some(deadline) => deadline,
        None => {
            eprintln!("failure: timeout duration cannot be represented by Instant");
            let stats = RunStats::default();
            print_summary(&stats, config.iterations, false, Some("invalid timeout"));
            return 1;
        }
    };

    let mut context = RunContext {
        config,
        deadline,
        baseline: None,
        stats: RunStats::default(),
        first_violation: None,
    };

    let result = context.execute();
    let reason = match &result {
        Ok(()) => None,
        Err(error) => {
            eprintln!("failure: {error}");
            Some(error.clone())
        }
    };
    let ok = result.is_ok()
        && context.stats.successes == context.config.iterations
        && context.stats.invariant_violations == 0;

    print_summary(
        &context.stats,
        context.config.iterations,
        ok,
        reason.as_deref(),
    );

    if ok {
        0
    } else {
        1
    }
}

fn print_summary(stats: &RunStats, planned: u32, ok: bool, reason: Option<&str>) {
    let failures = planned.saturating_sub(stats.successes);
    println!(
        "summary: success={} failure={} planned={} attempted={} invariant_checks={} invariant_violations={} result={}",
        stats.successes,
        failures,
        planned,
        stats.attempted,
        stats.invariant_checks,
        stats.invariant_violations,
        if ok { "PASS" } else { "FAIL" }
    );
    if let Some(reason) = reason {
        println!("reason: {reason}");
    }
}

struct RunContext {
    config: Config,
    deadline: Instant,
    baseline: Option<InputBaseline>,
    stats: RunStats,
    first_violation: Option<String>,
}

impl RunContext {
    fn execute(&mut self) -> Result<(), String> {
        let baseline = InputBaseline::capture()?;
        println!("reference: {}", baseline.describe());
        self.baseline = Some(baseline);

        let (mut probe, button_hwnd, counter_hwnd) = ProbeWindow::create()?;
        println!(
            "probe_window: hwnd=0x{:x} create_visible=false show=SetWindowPos(SWP_NOACTIVATE|SWP_SHOWWINDOW) equivalent_to_SW_SHOWNOACTIVATE exstyle=WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW",
            hwnd_bits(probe.hwnd)
        );

        if !self.sample_invariant("before non-activating show") {
            return Err(self.violation_error());
        }

        // SetWindowPos with SWP_NOACTIVATE | SWP_SHOWWINDOW is equivalent to
        // ShowWindow(hwnd, SW_SHOWNOACTIVATE), and avoids ShowWindow's documented
        // first-call STARTUPINFO show-command override.
        unsafe {
            SetWindowPos(
                probe.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|error| format!("SetWindowPos(non-activating show) failed: {error}"))?;
            let _ = UpdateWindow(probe.hwnd);
        }

        if !self.sample_invariant("after non-activating show") {
            return Err(self.violation_error());
        }

        let (sender, receiver) = mpsc::channel::<WorkerEvent>();
        let root_bits = hwnd_bits(probe.hwnd);
        let button_bits = hwnd_bits(button_hwnd);
        let counter_bits = hwnd_bits(counter_hwnd);
        let iterations = self.config.iterations;
        let deadline = self.deadline;

        thread::Builder::new()
            .name("skyrise-uia-worker".to_string())
            .spawn(move || {
                run_uia_worker(
                    root_bits,
                    button_bits,
                    counter_bits,
                    iterations,
                    deadline,
                    sender,
                )
            })
            .map_err(|error| format!("failed to spawn UIA worker thread: {error}"))?;

        println!("uia_worker: started on a dedicated COM MTA thread");

        let mut worker_finished = false;
        let mut worker_error: Option<String> = None;
        let mut timeout_hit = false;
        let mut queue_closed = false;

        loop {
            if !pump_messages() {
                queue_closed = true;
                break;
            }
            if !self.sample_invariant("during UIA worker") {
                break;
            }
            if Instant::now() >= self.deadline {
                timeout_hit = true;
                break;
            }

            match receiver.recv_timeout(Duration::from_millis(5)) {
                Ok(WorkerEvent::Iteration {
                    iteration,
                    ok,
                    detail,
                }) => {
                    self.stats.attempted = self.stats.attempted.saturating_add(1);
                    if ok {
                        self.stats.successes = self.stats.successes.saturating_add(1);
                        println!("[uia] {iteration}/{iterations}: OK {detail}");
                    } else {
                        println!("[uia] {iteration}/{iterations}: FAIL {detail}");
                    }
                }
                Ok(WorkerEvent::Finished { error }) => {
                    worker_finished = true;
                    worker_error = error;
                    break;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    worker_error =
                        Some("UIA worker channel disconnected before Finished event".to_string());
                    break;
                }
            }
        }

        if self.first_violation.is_none() {
            let _ = pump_messages();
            self.sample_invariant("after UIA worker");
        }

        let destroy_result = probe.destroy();
        if self.first_violation.is_none() {
            self.sample_invariant("after test window destroy");
        }

        if let Some(violation) = &self.first_violation {
            return Err(format!(
                "input/foreground preservation violation: {violation}"
            ));
        }
        destroy_result?;

        if timeout_hit {
            return Err(format!(
                "hard timeout after {} ms; main thread destroyed its window and exits without joining the UIA worker",
                self.config.timeout_ms
            ));
        }
        if let Some(error) = worker_error {
            return Err(format!("UIA worker error: {error}"));
        }
        if queue_closed {
            return Err(
                "message queue received WM_QUIT; probe window was closed before completion"
                    .to_string(),
            );
        }
        if !worker_finished {
            return Err("UIA worker stopped without sending a completion event".to_string());
        }
        if self.stats.attempted < self.config.iterations {
            return Err(format!(
                "UIA worker ended early: attempted={} planned={}",
                self.stats.attempted, self.config.iterations
            ));
        }
        if self.stats.successes != self.config.iterations {
            return Err(format!(
                "UIA iteration failure: success={} planned={}",
                self.stats.successes, self.config.iterations
            ));
        }

        Ok(())
    }

    fn sample_invariant(&mut self, phase: &str) -> bool {
        self.stats.invariant_checks = self.stats.invariant_checks.saturating_add(1);
        let Some(baseline) = self.baseline.as_ref() else {
            return true;
        };

        match check_invariant(baseline) {
            Ok(()) => true,
            Err(reason) => {
                self.stats.invariant_violations = self.stats.invariant_violations.saturating_add(1);
                let detail = format!("{phase}: {reason}");
                eprintln!("[invariant] FAIL {detail}");
                if self.first_violation.is_none() {
                    self.first_violation = Some(detail);
                }
                false
            }
        }
    }

    fn violation_error(&self) -> String {
        format!(
            "input/foreground preservation violation: {}",
            self.first_violation
                .as_deref()
                .unwrap_or("unspecified invariant failure")
        )
    }
}

fn hwnd_bits(hwnd: HWND) -> usize {
    hwnd.0 as usize
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CursorSnapshot {
    x: i32,
    y: i32,
    flags: u32,
}

#[derive(Clone, Copy, Debug)]
struct InputBaseline {
    foreground: HWND,
    foreground_thread: u32,
    focus: HWND,
    cursor: CursorSnapshot,
}

impl InputBaseline {
    fn capture() -> Result<Self, String> {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            return Err(
                "no existing foreground window is available; run this probe from an interactive Windows desktop with a normal reference window focused"
                    .to_string(),
            );
        }

        let foreground_thread = unsafe { GetWindowThreadProcessId(foreground, None) };
        if foreground_thread == 0 {
            return Err(
                "GetWindowThreadProcessId returned 0 for the foreground window".to_string(),
            );
        }

        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetGUIThreadInfo(foreground_thread, &mut info) }.map_err(|error| {
            format!("GetGUIThreadInfo failed while capturing the focus baseline: {error}")
        })?;

        let cursor = capture_cursor()?;
        Ok(Self {
            foreground,
            foreground_thread,
            focus: info.hwndFocus,
            cursor,
        })
    }

    fn describe(&self) -> String {
        format!(
            "foreground=0x{:x} thread={} focus=0x{:x} cursor=({}, {}) cursor_flags=0x{:x}",
            hwnd_bits(self.foreground),
            self.foreground_thread,
            hwnd_bits(self.focus),
            self.cursor.x,
            self.cursor.y,
            self.cursor.flags
        )
    }
}

fn capture_cursor() -> Result<CursorSnapshot, String> {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetCursorInfo(&mut info) }
        .map_err(|error| format!("GetCursorInfo failed: {error}"))?;
    Ok(CursorSnapshot {
        x: info.ptScreenPos.x,
        y: info.ptScreenPos.y,
        flags: info.flags.0,
    })
}

fn check_invariant(baseline: &InputBaseline) -> Result<(), String> {
    let mut issues = Vec::new();

    match capture_cursor() {
        Ok(cursor) if cursor != baseline.cursor => issues.push(format!(
            "cursor changed: expected position=({}, {}) flags=0x{:x}, got position=({}, {}) flags=0x{:x}",
            baseline.cursor.x,
            baseline.cursor.y,
            baseline.cursor.flags,
            cursor.x,
            cursor.y,
            cursor.flags
        )),
        Ok(_) => {}
        Err(error) => issues.push(error),
    }

    let foreground = unsafe { GetForegroundWindow() };
    if foreground != baseline.foreground {
        issues.push(format!(
            "foreground changed: expected 0x{:x}, got 0x{:x}",
            hwnd_bits(baseline.foreground),
            hwnd_bits(foreground)
        ));
    }

    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    match unsafe { GetGUIThreadInfo(baseline.foreground_thread, &mut info) } {
        Ok(()) => {
            if info.hwndFocus != baseline.focus {
                issues.push(format!(
                    "keyboard focus changed: expected 0x{:x}, got 0x{:x}",
                    hwnd_bits(baseline.focus),
                    hwnd_bits(info.hwndFocus)
                ));
            }
        }
        Err(error) => issues.push(format!(
            "GetGUIThreadInfo failed while rechecking keyboard focus: {error}"
        )),
    }

    if issues.is_empty() {
        Ok(())
    } else {
        Err(issues.join("; "))
    }
}

struct ProbeWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    class_name: PCWSTR,
}

impl ProbeWindow {
    fn create() -> Result<(Self, HWND, HWND), String> {
        let module = unsafe { GetModuleHandleW(None) }
            .map_err(|error| format!("GetModuleHandleW failed: {error}"))?;
        let hinstance = HINSTANCE(module.0);
        let class_name = w!("SkyRiseUiaProbeWindowClass");
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|error| format!("LoadCursorW failed: {error}"))?;

        let window_class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(probe_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: HICON::default(),
            hCursor: cursor,
            hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
            lpszMenuName: PCWSTR::null(),
            lpszClassName: class_name,
            hIconSm: HICON::default(),
        };

        if unsafe { RegisterClassExW(&window_class) } == 0 {
            let error = windows::core::Error::from_thread();
            return Err(format!("RegisterClassExW failed: {error}"));
        }

        let mut probe = Self {
            hwnd: HWND::default(),
            hinstance,
            class_name,
        };

        let parent_style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let parent_ex_style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let mut client_rect = RECT {
            left: 0,
            top: 0,
            right: 400,
            bottom: 100,
        };
        unsafe { AdjustWindowRectEx(&mut client_rect, parent_style, false, parent_ex_style) }
            .map_err(|error| format!("AdjustWindowRectEx failed: {error}"))?;
        let window_width = client_rect.right - client_rect.left;
        let window_height = client_rect.bottom - client_rect.top;

        let hwnd = unsafe {
            CreateWindowExW(
                parent_ex_style,
                class_name,
                w!("SkyRise UIA Probe - non-sensitive test window"),
                parent_style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                window_width,
                window_height,
                None,
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(|error| format!("CreateWindowExW(parent) failed: {error}"))?;
        probe.hwnd = hwnd;

        let button = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Invoke increment"),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_PUSHBUTTON as u32),
                20,
                20,
                190,
                38,
                Some(hwnd),
                Some(HMENU(ID_BUTTON as *mut c_void)),
                Some(hinstance),
                None,
            )
        }
        .map_err(|error| format!("CreateWindowExW(button) failed: {error}"))?;

        let counter = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!("0"),
                WINDOW_STYLE(
                    WS_CHILD.0
                        | WS_VISIBLE.0
                        | WS_BORDER.0
                        | ES_READONLY as u32
                        | ES_CENTER as u32
                        | ES_AUTOHSCROLL as u32,
                ),
                225,
                20,
                145,
                38,
                Some(hwnd),
                Some(HMENU(ID_COUNTER as *mut c_void)),
                Some(hinstance),
                None,
            )
        }
        .map_err(|error| format!("CreateWindowExW(counter) failed: {error}"))?;

        COUNTER_VALUE.store(0, Ordering::Release);
        COUNTER_HWND.store(hwnd_bits(counter), Ordering::Release);
        BUTTON_HWND.store(hwnd_bits(button), Ordering::Release);

        Ok((probe, button, counter))
    }

    fn destroy(&mut self) -> Result<(), String> {
        if self.hwnd.0.is_null() {
            return Ok(());
        }

        let hwnd = self.hwnd;
        let exists = unsafe { IsWindow(Some(hwnd)).as_bool() };
        if exists {
            unsafe { DestroyWindow(hwnd) }
                .map_err(|error| format!("DestroyWindow failed: {error}"))?;
        }
        self.hwnd = HWND::default();
        Ok(())
    }
}

impl Drop for ProbeWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
        self.hwnd = HWND::default();
        let _ = unsafe { UnregisterClassW(self.class_name, Some(self.hinstance)) };
    }
}

unsafe extern "system" fn probe_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            let control_id = wparam.0 & 0xffff;
            let notification = ((wparam.0 >> 16) & 0xffff) as u32;
            let known_button = BUTTON_HWND.load(Ordering::Acquire);
            let from_owned_button = known_button != 0 && lparam.0 as usize == known_button;

            if control_id == ID_BUTTON && notification == BN_CLICKED && from_owned_button {
                let next_value = COUNTER_VALUE.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                let text = next_value.to_string();
                let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                let counter_bits = COUNTER_HWND.load(Ordering::Acquire);
                if counter_bits != 0 {
                    let counter = HWND(counter_bits as *mut c_void);
                    let _ = unsafe { SetWindowTextW(counter, PCWSTR(wide.as_ptr())) };
                }
                return LRESULT(0);
            }

            unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn pump_messages() -> bool {
    let mut message = MSG::default();
    loop {
        let has_message = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() };
        if !has_message {
            return true;
        }
        if message.message == WM_QUIT {
            return false;
        }
        let _ = unsafe { TranslateMessage(&message) };
        let _ = unsafe { DispatchMessageW(&message) };
    }
}

enum WorkerEvent {
    Iteration {
        iteration: u32,
        ok: bool,
        detail: String,
    },
    Finished {
        error: Option<String>,
    },
}

struct ComGuard;

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn run_uia_worker(
    root_hwnd_bits: usize,
    button_hwnd_bits: usize,
    counter_hwnd_bits: usize,
    iterations: u32,
    deadline: Instant,
    sender: Sender<WorkerEvent>,
) {
    let com_guard = match unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
        Ok(()) => ComGuard,
        Err(error) => {
            let _ = sender.send(WorkerEvent::Finished {
                error: Some(format!(
                    "CoInitializeEx(COINIT_MULTITHREADED) failed: {error}"
                )),
            });
            return;
        }
    };

    let outcome = run_uia_worker_body(
        root_hwnd_bits,
        button_hwnd_bits,
        counter_hwnd_bits,
        iterations,
        deadline,
        &sender,
    );
    drop(com_guard);

    let _ = sender.send(WorkerEvent::Finished {
        error: outcome.err(),
    });
}

fn run_uia_worker_body(
    root_hwnd_bits: usize,
    button_hwnd_bits: usize,
    counter_hwnd_bits: usize,
    iterations: u32,
    deadline: Instant,
    sender: &Sender<WorkerEvent>,
) -> Result<(), String> {
    let root_hwnd = HWND(root_hwnd_bits as *mut c_void);
    let button_hwnd = HWND(button_hwnd_bits as *mut c_void);
    let counter_hwnd = HWND(counter_hwnd_bits as *mut c_void);

    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None::<&IUnknown>, CLSCTX_INPROC_SERVER) }
            .map_err(|error| format!("CoCreateInstance(CUIAutomation) failed: {error}"))?;

    let bindings = acquire_bindings(&automation, root_hwnd, button_hwnd, counter_hwnd, deadline)?;

    for iteration in 1..=iterations {
        if Instant::now() >= deadline {
            return Err(format!(
                "UIA worker deadline reached before iteration {iteration}/{iterations}"
            ));
        }

        let outcome = run_iteration(&bindings, deadline);
        let (ok, detail) = match outcome {
            Ok(observation) => (
                true,
                format!(
                    "counter {} -> {}; read_only=true; probe_focus=false",
                    observation.before, observation.after
                ),
            ),
            Err(error) => (false, error),
        };

        if sender
            .send(WorkerEvent::Iteration {
                iteration,
                ok,
                detail,
            })
            .is_err()
        {
            return Err("main thread receiver disconnected; UIA worker stopped".to_string());
        }
    }

    Ok(())
}

struct UiaBindings {
    button: IUIAutomationElement,
    counter: IUIAutomationElement,
    invoke: IUIAutomationInvokePattern,
    value: IUIAutomationValuePattern,
}

fn acquire_bindings(
    automation: &IUIAutomation,
    root_hwnd: HWND,
    button_hwnd: HWND,
    counter_hwnd: HWND,
    deadline: Instant,
) -> Result<UiaBindings, String> {
    loop {
        match try_acquire_bindings(automation, root_hwnd, button_hwnd, counter_hwnd) {
            Ok(bindings) => return Ok(bindings),
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timed out locating and validating the probe's own UIA controls: {error}"
                    ));
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn try_acquire_bindings(
    automation: &IUIAutomation,
    root_hwnd: HWND,
    button_hwnd: HWND,
    counter_hwnd: HWND,
) -> Result<UiaBindings, String> {
    let root = unsafe { automation.ElementFromHandle(root_hwnd) }
        .map_err(|error| format!("IUIAutomation::ElementFromHandle(own window) failed: {error}"))?;
    let condition: IUIAutomationCondition = unsafe { automation.CreateTrueCondition() }
        .map_err(|error| format!("IUIAutomation::CreateTrueCondition failed: {error}"))?;
    let elements = unsafe { root.FindAll(TreeScope_Descendants, &condition) }
        .map_err(|error| format!("FindAll on own window failed: {error}"))?;
    let length = unsafe { elements.Length() }
        .map_err(|error| format!("IUIAutomationElementArray::Length failed: {error}"))?;

    let mut button: Option<IUIAutomationElement> = None;
    let mut counter: Option<IUIAutomationElement> = None;

    for index in 0..length {
        let element = unsafe { elements.GetElement(index) }.map_err(|error| {
            format!("IUIAutomationElementArray::GetElement({index}) failed: {error}")
        })?;
        let native_hwnd = unsafe { element.CurrentNativeWindowHandle() }
            .map_err(|error| format!("CurrentNativeWindowHandle failed: {error}"))?;
        let class_name = unsafe { element.CurrentClassName() }
            .map_err(|error| format!("CurrentClassName failed: {error}"))?
            .to_string();

        if native_hwnd == button_hwnd {
            if !class_name.eq_ignore_ascii_case("Button") {
                return Err(format!(
                    "owned button HWND is exposed with unexpected Win32 class {class_name:?}"
                ));
            }
            let control_type = unsafe { element.CurrentControlType() }
                .map_err(|error| format!("button CurrentControlType failed: {error}"))?;
            if control_type != UIA_ButtonControlTypeId {
                return Err(format!(
                    "owned button is not UIA Button control type (got {:?})",
                    control_type
                ));
            }
            let name = unsafe { element.CurrentName() }
                .map_err(|error| format!("button CurrentName failed: {error}"))?
                .to_string();
            if name != BUTTON_TEXT {
                return Err(format!(
                    "owned button UIA Name is {name:?}, expected {BUTTON_TEXT:?}"
                ));
            }
            let enabled = unsafe { element.CurrentIsEnabled() }
                .map_err(|error| format!("button CurrentIsEnabled failed: {error}"))?
                .as_bool();
            if !enabled {
                return Err("owned button is disabled".to_string());
            }
            button = Some(element);
        } else if native_hwnd == counter_hwnd {
            if !class_name.eq_ignore_ascii_case("Edit") {
                return Err(format!(
                    "owned counter HWND is exposed with unexpected Win32 class {class_name:?}"
                ));
            }
            let control_type = unsafe { element.CurrentControlType() }
                .map_err(|error| format!("counter CurrentControlType failed: {error}"))?;
            if control_type != UIA_EditControlTypeId {
                return Err(format!(
                    "owned read-only counter is not UIA Edit control type (got {:?})",
                    control_type
                ));
            }
            counter = Some(element);
        }
    }

    let button = button.ok_or_else(|| {
        "own button HWND was not found among UIA descendants of the own probe window".to_string()
    })?;
    let counter = counter.ok_or_else(|| {
        "own counter HWND was not found among UIA descendants of the own probe window".to_string()
    })?;

    let invoke: IUIAutomationInvokePattern =
        unsafe { button.GetCurrentPatternAs(UIA_InvokePatternId) }
            .map_err(|error| format!("button does not provide UIA InvokePattern: {error}"))?;
    let value: IUIAutomationValuePattern =
        unsafe { counter.GetCurrentPatternAs(UIA_ValuePatternId) }
            .map_err(|error| format!("counter does not provide UIA ValuePattern: {error}"))?;

    let read_only = unsafe { value.CurrentIsReadOnly() }
        .map_err(|error| format!("counter ValuePattern CurrentIsReadOnly failed: {error}"))?
        .as_bool();
    if !read_only {
        return Err("counter ValuePattern reports CurrentIsReadOnly=false".to_string());
    }

    let initial_text = unsafe { value.CurrentValue() }
        .map_err(|error| format!("counter ValuePattern CurrentValue failed: {error}"))?
        .to_string();
    let initial_value = parse_counter_display(&initial_text)
        .ok_or_else(|| format!("initial counter text is not a decimal u32: {initial_text:?}"))?;
    if initial_value != 0 {
        return Err(format!(
            "initial counter must be 0 before the first Invoke, got {initial_value}"
        ));
    }

    Ok(UiaBindings {
        button,
        counter,
        invoke,
        value,
    })
}

struct IterationObservation {
    before: u32,
    after: u32,
}

fn run_iteration(
    bindings: &UiaBindings,
    deadline: Instant,
) -> Result<IterationObservation, String> {
    check_probe_controls_not_focused(bindings, "before Invoke")?;

    let read_only_before = unsafe { bindings.value.CurrentIsReadOnly() }
        .map_err(|error| format!("CurrentIsReadOnly before Invoke failed: {error}"))?
        .as_bool();
    if !read_only_before {
        return Err("counter became writable before Invoke (CurrentIsReadOnly=false)".to_string());
    }

    let before_text = unsafe { bindings.value.CurrentValue() }
        .map_err(|error| format!("CurrentValue before Invoke failed: {error}"))?
        .to_string();
    let before = parse_counter_display(&before_text).ok_or_else(|| {
        format!("counter text before Invoke is not a decimal u32: {before_text:?}")
    })?;

    unsafe { bindings.invoke.Invoke() }
        .map_err(|error| format!("IUIAutomationInvokePattern::Invoke failed: {error}"))?;

    check_probe_controls_not_focused(bindings, "immediately after Invoke")?;

    let expected = before
        .checked_add(1)
        .ok_or_else(|| "counter would overflow u32".to_string())?;
    let readback_deadline = min(deadline, Instant::now() + Duration::from_millis(1_000));

    loop {
        check_probe_controls_not_focused(bindings, "during counter readback")?;

        let read_only_now = unsafe { bindings.value.CurrentIsReadOnly() }
            .map_err(|error| format!("CurrentIsReadOnly during readback failed: {error}"))?
            .as_bool();
        if !read_only_now {
            return Err(
                "counter became writable after Invoke (CurrentIsReadOnly=false)".to_string(),
            );
        }

        let last_text = unsafe { bindings.value.CurrentValue() }
            .map_err(|error| format!("CurrentValue during readback failed: {error}"))?
            .to_string();

        if let Some(actual) = parse_counter_display(&last_text) {
            if actual == expected {
                return Ok(IterationObservation {
                    before,
                    after: actual,
                });
            }
            if actual > expected {
                return Err(format!(
                    "counter advanced past expected value: before={before}, expected={expected}, actual={actual}"
                ));
            }
        }

        if Instant::now() >= readback_deadline {
            return Err(format!(
                "counter readback mismatch/timeout: before={before}, expected={expected}, last={last_text:?}"
            ));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn check_probe_controls_not_focused(bindings: &UiaBindings, stage: &str) -> Result<(), String> {
    let button_has_focus = unsafe { bindings.button.CurrentHasKeyboardFocus() }
        .map_err(|error| format!("button CurrentHasKeyboardFocus ({stage}) failed: {error}"))?
        .as_bool();
    let counter_has_focus = unsafe { bindings.counter.CurrentHasKeyboardFocus() }
        .map_err(|error| format!("counter CurrentHasKeyboardFocus ({stage}) failed: {error}"))?
        .as_bool();

    if button_has_focus || counter_has_focus {
        Err(format!(
            "UIA reports keyboard focus on the probe controls ({stage}): button={button_has_focus}, counter={counter_has_focus}"
        ))
    } else {
        Ok(())
    }
}
