using System;
using System.ComponentModel;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Automation;
using System.Windows.Forms;

namespace SkyRise.Guide
{
    internal enum GuideStatus
    {
        Found,
        Ambiguous,
        Missing,
        Unsupported,
        Error
    }

    internal enum UiControlKind
    {
        Button,
        MenuItem,
        TabItem,
        CheckBox,
        RadioButton,
        Hyperlink
    }

    internal enum ArrowSide
    {
        Top,
        Bottom,
        Left,
        Right
    }

    internal struct PixelBounds
    {
        public int X;
        public int Y;
        public int Width;
        public int Height;

        public PixelBounds(int x, int y, int width, int height)
        {
            X = x;
            Y = y;
            Width = width;
            Height = height;
        }

        public int Right { get { return X + Width; } }
        public int Bottom { get { return Y + Height; } }

        public bool IsUsable
        {
            get
            {
                return Width > 0 && Height > 0 &&
                    X > -1000000 && Y > -1000000 &&
                    Width <= 100000 && Height <= 100000;
            }
        }
    }

    internal sealed class ControlSnapshot
    {
        public readonly UiControlKind Kind;
        public readonly string Name;
        public readonly bool IsVisible;
        public readonly bool IsPassword;
        public readonly PixelBounds Bounds;

        public ControlSnapshot(UiControlKind kind, string name, bool isVisible, bool isPassword, PixelBounds bounds)
        {
            Kind = kind;
            Name = name;
            IsVisible = isVisible;
            IsPassword = isPassword;
            Bounds = bounds;
        }
    }

    internal struct MatchResult
    {
        public GuideStatus Status;
        public PixelBounds Bounds;

        public MatchResult(GuideStatus status, PixelBounds bounds)
        {
            Status = status;
            Bounds = bounds;
        }

        public static MatchResult Of(GuideStatus status)
        {
            return new MatchResult(status, new PixelBounds());
        }
    }

    internal static class ControlQuery
    {
        public const int MaxLength = 60;

        public static bool TryNormalize(string raw, out string query)
        {
            query = null;
            if (raw == null)
            {
                return false;
            }

            string value = raw;
            if (value.Length > 0 && value[0] == '\uFEFF')
            {
                value = value.Substring(1);
            }
            value = value.Trim();
            if (value.Length < 1 || value.Length > MaxLength)
            {
                return false;
            }
            for (int i = 0; i < value.Length; i++)
            {
                char c = value[i];
                if (c == '\0' || c == '\r' || c == '\n')
                {
                    return false;
                }
            }

            query = value;
            return true;
        }
    }

    internal sealed class MatchAccumulator
    {
        private readonly string query;
        private int exactCount;
        private int substringCount;
        private PixelBounds exactFirst;
        private PixelBounds substringFirst;

        public MatchAccumulator(string query)
        {
            this.query = query;
        }

        public static bool IsAllowedKind(UiControlKind kind)
        {
            return kind == UiControlKind.Button ||
                kind == UiControlKind.MenuItem ||
                kind == UiControlKind.TabItem ||
                kind == UiControlKind.CheckBox ||
                kind == UiControlKind.RadioButton ||
                kind == UiControlKind.Hyperlink;
        }

        public void Add(ControlSnapshot candidate)
        {
            if (candidate == null || !candidate.IsVisible || candidate.IsPassword)
            {
                return;
            }
            if (!IsAllowedKind(candidate.Kind) || !candidate.Bounds.IsUsable || candidate.Name == null)
            {
                return;
            }

            string name = candidate.Name.Trim();
            if (name.Length == 0)
            {
                return;
            }

            if (string.Equals(name, query, StringComparison.OrdinalIgnoreCase))
            {
                if (exactCount < 2)
                {
                    exactCount++;
                }
                if (exactCount == 1)
                {
                    exactFirst = candidate.Bounds;
                }
            }
            else if (name.IndexOf(query, StringComparison.OrdinalIgnoreCase) >= 0)
            {
                if (substringCount < 2)
                {
                    substringCount++;
                }
                if (substringCount == 1)
                {
                    substringFirst = candidate.Bounds;
                }
            }
        }

        public MatchResult Complete()
        {
            if (exactCount == 1)
            {
                return new MatchResult(GuideStatus.Found, exactFirst);
            }
            if (exactCount > 1)
            {
                return MatchResult.Of(GuideStatus.Ambiguous);
            }
            if (substringCount == 1)
            {
                return new MatchResult(GuideStatus.Found, substringFirst);
            }
            if (substringCount > 1)
            {
                return MatchResult.Of(GuideStatus.Ambiguous);
            }
            return MatchResult.Of(GuideStatus.Missing);
        }
    }

    internal static class StatusProtocol
    {
        public static string ToAscii(GuideStatus status)
        {
            switch (status)
            {
                case GuideStatus.Found: return "found";
                case GuideStatus.Ambiguous: return "ambiguous";
                case GuideStatus.Missing: return "missing";
                case GuideStatus.Unsupported: return "unsupported";
                default: return "error";
            }
        }

        public static void WriteStatus(GuideStatus status)
        {
            WriteAsciiLine(ToAscii(status));
        }

        public static void WriteAsciiLine(string line)
        {
            try
            {
                byte[] bytes = Encoding.ASCII.GetBytes(line + "\n");
                using (Stream stdout = Console.OpenStandardOutput())
                {
                    stdout.Write(bytes, 0, bytes.Length);
                    stdout.Flush();
                }
            }
            catch (IOException)
            {
            }
            catch (ObjectDisposedException)
            {
            }
        }
    }

    internal static class Utf8Input
    {
        private const int MaxInputBytes = 512;

        public static bool TryReadLine(out string line)
        {
            line = null;
            try
            {
                using (Stream input = Console.OpenStandardInput())
                {
                    byte[] buffer = new byte[MaxInputBytes];
                    int count = 0;
                    bool sawByte = false;
                    while (true)
                    {
                        int value = input.ReadByte();
                        if (value < 0)
                        {
                            break;
                        }
                        sawByte = true;
                        if (value == '\n')
                        {
                            break;
                        }
                        if (count >= buffer.Length)
                        {
                            return false;
                        }
                        buffer[count++] = (byte)value;
                    }

                    if (!sawByte)
                    {
                        return false;
                    }
                    if (count > 0 && buffer[count - 1] == 13)
                    {
                        count--;
                    }

                    UTF8Encoding utf8 = new UTF8Encoding(false, true);
                    line = utf8.GetString(buffer, 0, count);
                    return true;
                }
            }
            catch (DecoderFallbackException)
            {
                return false;
            }
            catch (IOException)
            {
                return false;
            }
            catch (UnauthorizedAccessException)
            {
                return false;
            }
        }
    }

    internal static class Program
    {
        [STAThread]
        private static int Main(string[] args)
        {
            if (args != null && args.Length == 1 && string.Equals(args[0], "--selftest", StringComparison.Ordinal))
            {
                DpiAwareness.Enable();
                bool passed = GuideSelfTest.Run();
                StatusProtocol.WriteAsciiLine(passed ? "selftest-ok" : "selftest-fail");
                return passed ? 0 : 1;
            }

            if (args != null && args.Length == 1 && string.Equals(args[0], "--watch-selftest", StringComparison.Ordinal))
            {
                DpiAwareness.Enable();
                bool passed = WatchSelfTest.Run();
                StatusProtocol.WriteAsciiLine(passed ? "watch-selftest-ok" : "watch-selftest-fail");
                return passed ? 0 : 1;
            }

            if (args != null && args.Length == 1 && string.Equals(args[0], "--watch", StringComparison.Ordinal))
            {
                try
                {
                    DpiAwareness.Enable();
                }
                catch (Exception) { }
                return WatchController.Run();
            }

            if (args == null || args.Length != 1 || !string.Equals(args[0], "--find", StringComparison.Ordinal))
            {
                StatusProtocol.WriteStatus(GuideStatus.Error);
                return 1;
            }

            try
            {
                DpiAwareness.Enable();
            }
            catch (Exception) { }

            GuideStatus status = FindController.Run();
            StatusProtocol.WriteStatus(status);
            return status == GuideStatus.Error ? 1 : 0;
        }
    }

    internal static class FindController
    {
        private const int HoverDelayMs = 3000;
        private const int UiaSearchTimeoutMs = 5400;
        private static readonly uint HostProcessId = ReadHostProcessId();

        [DllImport("user32.dll")]
        private static extern bool GetCursorPos(out NativeMethods.POINT point);

        [DllImport("user32.dll")]
        private static extern IntPtr WindowFromPoint(NativeMethods.POINT point);

        // UIA IsOffscreen can be false even for a fully covered control. Check
        // the control's center against the selected top-level window as well.
        internal static bool CoversCenter(IntPtr root, PixelBounds bounds)
        {
            NativeMethods.POINT center = new NativeMethods.POINT();
            center.X = bounds.X + bounds.Width / 2;
            center.Y = bounds.Y + bounds.Height / 2;
            IntPtr hit = WindowFromPoint(center);
            return hit != IntPtr.Zero && NativeMethods.GetAncestor(hit, NativeMethods.GA_ROOT) == root;
        }

        internal struct TargetWindow
        {
            public IntPtr Handle;
            public uint ProcessId;
            public NativeMethods.RECT Rect;
        }

        public static GuideStatus Run()
        {
            try
            {
                string raw;
                if (!Utf8Input.TryReadLine(out raw))
                {
                    return GuideStatus.Error;
                }

                string query;
                if (!ControlQuery.TryNormalize(raw, out query))
                {
                    return GuideStatus.Error;
                }

                Thread.Sleep(HoverDelayMs);

                NativeMethods.POINT cursor;
                TargetWindow target;
                GuideStatus captureFailure;
                if (!TryCaptureHoveredWindow(out target, out cursor, out captureFailure))
                {
                    return captureFailure;
                }

                UiaSearchJob job = new UiaSearchJob(target.Handle, query);
                job.Start();
                MatchResult match;
                if (!job.TryWait(UiaSearchTimeoutMs, out match))
                {
                    return GuideStatus.Error;
                }
                if (match.Status != GuideStatus.Found)
                {
                    return match.Status;
                }

                // Reject a moved, replaced or hidden window. Individual controls may still reflow.
                if (!IsStillOriginalTarget(target, cursor))
                {
                    return GuideStatus.Unsupported;
                }

                MonitorMetrics metrics = DisplayMetrics.Read(target.Handle);
                AnnotationRunner.Show(match.Bounds, metrics);
                return GuideStatus.Found;
            }
            catch (Exception)
            {
                return GuideStatus.Error;
            }
        }

        internal static bool TryCaptureHoveredWindow(
            out TargetWindow target,
            out NativeMethods.POINT cursor,
            out GuideStatus failure)
        {
            target = new TargetWindow();
            cursor = new NativeMethods.POINT();
            failure = GuideStatus.Unsupported;

            if (!GetCursorPos(out cursor))
            {
                failure = GuideStatus.Error;
                return false;
            }

            IntPtr hit = WindowFromPoint(cursor);
            if (hit == IntPtr.Zero)
            {
                return false;
            }

            IntPtr root = NativeMethods.GetAncestor(hit, NativeMethods.GA_ROOT);
            if (!TryCaptureTarget(root, out target))
            {
                return false;
            }

            failure = GuideStatus.Found;
            return true;
        }

        private static bool TryCaptureTarget(IntPtr root, out TargetWindow target)
        {
            target = new TargetWindow();
            target.Handle = root;

            if (root == IntPtr.Zero || !NativeMethods.IsWindow(root) ||
                !NativeMethods.IsWindowVisible(root) || NativeMethods.IsIconic(root))
            {
                return false;
            }
            if (root == NativeMethods.GetDesktopWindow() || root == NativeMethods.GetShellWindow())
            {
                return false;
            }

            NativeMethods.RECT rect;
            if (!NativeMethods.GetWindowRect(root, out rect) ||
                rect.Right <= rect.Left || rect.Bottom <= rect.Top)
            {
                return false;
            }

            uint processId;
            if (!TryGetProcessId(root, out processId))
            {
                return false;
            }
            if (processId == NativeMethods.GetCurrentProcessId() ||
                (HostProcessId != 0 && processId == HostProcessId))
            {
                return false;
            }

            StringBuilder className = new StringBuilder(256);
            if (NativeMethods.GetClassName(root, className, className.Capacity) <= 0)
            {
                return false;
            }
            string name = className.ToString();
            if (string.Equals(name, "Progman", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(name, "WorkerW", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(name, "Shell_TrayWnd", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(name, "Shell_SecondaryTrayWnd", StringComparison.OrdinalIgnoreCase))
            {
                return false;
            }

            target.ProcessId = processId;
            target.Rect = rect;
            return true;
        }

        private static bool IsStillOriginalTarget(TargetWindow target, NativeMethods.POINT cursor)
        {
            if (target.Handle == IntPtr.Zero || !NativeMethods.IsWindow(target.Handle) ||
                !NativeMethods.IsWindowVisible(target.Handle) || NativeMethods.IsIconic(target.Handle))
            {
                return false;
            }

            uint processId;
            if (!TryGetProcessId(target.Handle, out processId) || processId != target.ProcessId)
            {
                return false;
            }

            NativeMethods.RECT rect;
            if (!NativeMethods.GetWindowRect(target.Handle, out rect) ||
                rect.Left != target.Rect.Left || rect.Top != target.Rect.Top ||
                rect.Right != target.Rect.Right || rect.Bottom != target.Rect.Bottom)
            {
                return false;
            }

            IntPtr hit = WindowFromPoint(cursor);
            return hit != IntPtr.Zero &&
                NativeMethods.GetAncestor(hit, NativeMethods.GA_ROOT) == target.Handle;
        }

        private static bool TryGetProcessId(IntPtr hwnd, out uint processId)
        {
            processId = 0;
            return NativeMethods.GetWindowThreadProcessId(hwnd, out processId) != 0 &&
                processId != 0 && processId != uint.MaxValue;
        }

        private static uint ReadHostProcessId()
        {
            try
            {
                string value = Environment.GetEnvironmentVariable("SKYRISE_HOST_PID");
                if (string.IsNullOrEmpty(value))
                {
                    return 0;
                }
                uint processId;
                if (uint.TryParse(value.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out processId) &&
                    processId > 0 && processId != uint.MaxValue)
                {
                    return processId;
                }
            }
            catch (Exception) { }
            return 0;
        }
    }

    internal sealed class UiaSearchJob
    {
        private readonly IntPtr rootHandle;
        private readonly string query;
        // Used only for repeated comparisons against our own synthetic test window.
        internal readonly List<ControlSnapshot> TestSnapshot;
        private readonly ManualResetEventSlim completed = new ManualResetEventSlim(false);
        private readonly object gate = new object();
        private MatchResult result = MatchResult.Of(GuideStatus.Error);

        public UiaSearchJob(IntPtr rootHandle, string query, bool captureTestData = false)
        {
            if (captureTestData) TestSnapshot = new List<ControlSnapshot>();
            this.rootHandle = rootHandle;
            this.query = query;
        }

        public bool IsCompleted
        {
            get { return completed.IsSet; }
        }

        public void Start()
        {
            Thread thread = new Thread(Run);
            thread.IsBackground = true;
            thread.Name = "SkyRiseGuideUIA";
            thread.SetApartmentState(ApartmentState.MTA);
            thread.Start();
        }

        public bool TryWait(int timeoutMs, out MatchResult value)
        {
            if (!completed.Wait(timeoutMs))
            {
                value = MatchResult.Of(GuideStatus.Error);
                return false;
            }
            lock (gate)
            {
                value = result;
            }
            completed.Dispose();
            return true;
        }

        private void Run()
        {
            MatchResult found = MatchResult.Of(GuideStatus.Error);
            try
            {
                found = UiaControlFinder.Find(rootHandle, query, TestSnapshot);
            }
            catch (Exception)
            {
                found = MatchResult.Of(GuideStatus.Error);
            }
            finally
            {
                lock (gate)
                {
                    result = found;
                }
                completed.Set();
            }
        }
    }

    internal static class UiaControlFinder
    {
        public static MatchResult Find(IntPtr rootHandle, string query, List<ControlSnapshot> testSnapshot)
        {
            if (rootHandle == IntPtr.Zero)
            {
                return MatchResult.Of(GuideStatus.Unsupported);
            }

            AutomationElement root;
            try
            {
                root = AutomationElement.FromHandle(rootHandle);
            }
            catch (Exception ex)
            {
                return Failure(ex);
            }
            if (root == null)
            {
                return MatchResult.Of(GuideStatus.Unsupported);
            }

            Condition filter = new OrCondition(
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Button),
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.MenuItem),
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.TabItem),
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.CheckBox),
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.RadioButton),
                new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Hyperlink));

            AutomationElementCollection elements;
            try
            {
                // Query only the visible, non-password controls we can annotate. Retrieve
                // properties in one UIA call; no Value or Text patterns are requested.
                AndCondition eligible = new AndCondition(filter,
                    new PropertyCondition(AutomationElement.IsOffscreenProperty, false),
                    new PropertyCondition(AutomationElement.IsPasswordProperty, false));
                CacheRequest cache = new CacheRequest();
                cache.TreeScope = TreeScope.Element;
                cache.AutomationElementMode = AutomationElementMode.None;
                cache.Add(AutomationElement.ControlTypeProperty);
                cache.Add(AutomationElement.BoundingRectangleProperty);
                cache.Add(AutomationElement.NameProperty);
                using (cache.Activate())
                {
                    elements = root.FindAll(TreeScope.Descendants, eligible);
                }
            }
            catch (Exception ex)
            {
                return Failure(ex);
            }
            if (elements == null)
            {
                return MatchResult.Of(GuideStatus.Missing);
            }

            MatchAccumulator accumulator = new MatchAccumulator(query);
            int count = elements.Count;
            for (int i = 0; i < count; i++)
            {
                try
                {
                    ControlSnapshot snapshot;
                    if (TryReadSnapshot(elements[i], out snapshot))
                    {
                        accumulator.Add(snapshot);
                        if (testSnapshot != null) testSnapshot.Add(snapshot);
                    }
                }
                catch (Exception) { }
            }
            return accumulator.Complete();
        }

        private static MatchResult Failure(Exception exception)
        {
            bool unsupported = exception is ElementNotAvailableException ||
                exception is COMException ||
                exception is UnauthorizedAccessException ||
                exception is InvalidOperationException ||
                exception is NotSupportedException;
            return MatchResult.Of(unsupported ? GuideStatus.Unsupported : GuideStatus.Error);
        }

        private static bool TryReadSnapshot(AutomationElement element, out ControlSnapshot snapshot)
        {
            snapshot = null;
            if (element == null)
            {
                return false;
            }

            try
            {
                AutomationElement.AutomationElementInformation info = element.Cached;
                UiControlKind kind;
                if (!TryMapKind(info.ControlType, out kind)) return false;
                PixelBounds bounds;
                if (!TryConvertBounds(info.BoundingRectangle, out bounds))
                {
                    return false;
                }

                string name = info.Name;
                if (name == null)
                {
                    return false;
                }
                name = name.Trim();
                if (name.Length == 0)
                {
                    return false;
                }

                snapshot = new ControlSnapshot(kind, name, true, false, bounds);
                return true;
            }
            catch (Exception)
            {
                return false;
            }
        }

        internal static bool TryMapKind(ControlType type, out UiControlKind kind)
        {
            kind = UiControlKind.Button;
            if (type == null)
            {
                return false;
            }
            if (type == ControlType.Button) { kind = UiControlKind.Button; return true; }
            if (type == ControlType.MenuItem) { kind = UiControlKind.MenuItem; return true; }
            if (type == ControlType.TabItem) { kind = UiControlKind.TabItem; return true; }
            if (type == ControlType.CheckBox) { kind = UiControlKind.CheckBox; return true; }
            if (type == ControlType.RadioButton) { kind = UiControlKind.RadioButton; return true; }
            if (type == ControlType.Hyperlink) { kind = UiControlKind.Hyperlink; return true; }
            return false;
        }

        internal static bool TryConvertBounds(System.Windows.Rect rect, out PixelBounds bounds)
        {
            bounds = new PixelBounds();
            double left = rect.Left;
            double top = rect.Top;
            double right = rect.Right;
            double bottom = rect.Bottom;
            if (double.IsNaN(left) || double.IsNaN(top) || double.IsNaN(right) || double.IsNaN(bottom) ||
                double.IsInfinity(left) || double.IsInfinity(top) || double.IsInfinity(right) || double.IsInfinity(bottom))
            {
                return false;
            }
            left = Math.Floor(left);
            top = Math.Floor(top);
            right = Math.Ceiling(right);
            bottom = Math.Ceiling(bottom);
            if (left < -1000000 || top < -1000000 || right > 1000000 || bottom > 1000000)
            {
                return false;
            }

            int x = (int)left;
            int y = (int)top;
            int width = (int)(right - left);
            int height = (int)(bottom - top);
            if (width <= 0 || height <= 0)
            {
                return false;
            }
            bounds = new PixelBounds(x, y, width, height);
            return bounds.IsUsable;
        }
    }

    internal struct MonitorMetrics
    {
        public int Dpi;
        public bool HasWorkArea;
        public int WorkLeft;
        public int WorkTop;
        public int WorkRight;
        public int WorkBottom;
    }

    internal static class DisplayMetrics
    {
        public static MonitorMetrics Read(IntPtr rootHandle)
        {
            MonitorMetrics metrics = new MonitorMetrics();
            metrics.Dpi = 96;

            IntPtr monitor = IntPtr.Zero;
            try
            {
                monitor = NativeMethods.MonitorFromWindow(rootHandle, NativeMethods.MONITOR_DEFAULTTONEAREST);
            }
            catch (Exception) { }

            if (monitor != IntPtr.Zero)
            {
                try
                {
                    NativeMethods.MONITORINFO info = new NativeMethods.MONITORINFO();
                    info.cbSize = Marshal.SizeOf(typeof(NativeMethods.MONITORINFO));
                    if (NativeMethods.GetMonitorInfo(monitor, ref info))
                    {
                        metrics.HasWorkArea = true;
                        metrics.WorkLeft = info.rcWork.Left;
                        metrics.WorkTop = info.rcWork.Top;
                        metrics.WorkRight = info.rcWork.Right;
                        metrics.WorkBottom = info.rcWork.Bottom;
                    }
                }
                catch (Exception) { }

                try
                {
                    uint dpiX;
                    uint dpiY;
                    if (NativeMethods.GetDpiForMonitor(monitor, NativeMethods.MDT_EFFECTIVE_DPI, out dpiX, out dpiY) == 0 &&
                        dpiX >= 72 && dpiX <= 768)
                    {
                        metrics.Dpi = (int)dpiX;
                    }
                }
                catch (Exception) { }
            }

            if (metrics.Dpi == 96)
            {
                try
                {
                    uint dpi = NativeMethods.GetDpiForWindow(rootHandle);
                    if (dpi >= 72 && dpi <= 768)
                    {
                        metrics.Dpi = (int)dpi;
                    }
                }
                catch (Exception) { }
            }

            return metrics;
        }
    }

    internal static class DpiAwareness
    {
        public static void Enable()
        {
            try
            {
                if (NativeMethods.SetProcessDpiAwarenessContext(new IntPtr(-4)))
                {
                    return;
                }
            }
            catch (Exception) { }

            try
            {
                if (NativeMethods.SetProcessDpiAwareness(2) == 0)
                {
                    return;
                }
            }
            catch (Exception) { }

            try
            {
                NativeMethods.SetProcessDPIAware();
            }
            catch (Exception) { }
        }
    }

    internal static class AnnotationRunner
    {
        private const int DurationMs = 3000;
        private const int PaddingDip = 30;
        private const long MaxOverlayPixels = 16000000L;

        public static void Show(PixelBounds target, MonitorMetrics metrics, int durationMs = DurationMs)
        {
            float scale = metrics.Dpi / 96f;
            if (scale < 0.5f)
            {
                scale = 0.5f;
            }
            else if (scale > 8f)
            {
                scale = 8f;
            }

            int pad = (int)Math.Ceiling(PaddingDip * scale);
            int overlayX;
            int overlayY;
            int overlayWidth;
            int overlayHeight;
            try
            {
                overlayX = checked(target.X - pad);
                overlayY = checked(target.Y - pad);
                overlayWidth = checked(target.Width + pad * 2);
                overlayHeight = checked(target.Height + pad * 2);
            }
            catch (OverflowException)
            {
                throw new InvalidOperationException("Overlay bounds overflow");
            }

            if (overlayWidth <= 0 || overlayHeight <= 0 || overlayWidth > 16384 || overlayHeight > 16384 ||
                (long)overlayWidth * overlayHeight > MaxOverlayPixels)
            {
                throw new InvalidOperationException("Target bounds too large");
            }

            PixelBounds overlay = new PixelBounds(overlayX, overlayY, overlayWidth, overlayHeight);
            ArrowSide side = ChooseArrowSide(target, metrics, scale);

            using (HighlightOverlay form = new HighlightOverlay(target, overlay, scale, side))
            {
                form.ShowAnnotation();
                try
                {
                    using (System.Windows.Forms.Timer timer = new System.Windows.Forms.Timer())
                    using (ApplicationContext context = new ApplicationContext())
                    {
                        timer.Interval = durationMs;
                        timer.Tick += delegate(object sender, EventArgs e)
                        {
                            timer.Stop();
                            context.ExitThread();
                        };
                        timer.Start();
                        Application.Run(context);
                    }
                }
                finally
                {
                    form.CloseWithoutActivation();
                }
            }
        }

        private static ArrowSide ChooseArrowSide(PixelBounds target, MonitorMetrics metrics, float scale)
        {
            if (!metrics.HasWorkArea)
            {
                return ArrowSide.Top;
            }

            int need = (int)Math.Ceiling(36f * scale);
            int above = target.Y - metrics.WorkTop;
            int below = metrics.WorkBottom - target.Bottom;
            int left = target.X - metrics.WorkLeft;
            int right = metrics.WorkRight - target.Right;

            if (above >= need || below >= need)
            {
                return below > above ? ArrowSide.Bottom : ArrowSide.Top;
            }
            if (left >= need || right >= need)
            {
                return right > left ? ArrowSide.Right : ArrowSide.Left;
            }
            if (below >= above && below >= left && below >= right)
            {
                return ArrowSide.Bottom;
            }
            if (right >= above && right >= below && right >= left)
            {
                return ArrowSide.Right;
            }
            if (left >= above && left >= below && left >= right)
            {
                return ArrowSide.Left;
            }
            return ArrowSide.Top;
        }
    }

    internal static class AnnotationPainter
    {
        private static readonly Color OutlineColor = Color.FromArgb(245, 8, 12, 20);
        private static readonly Color AccentColor = Color.FromArgb(255, 255, 214, 10);

        public static void Draw(Graphics graphics, int width, int height, PixelBounds target, PixelBounds overlay, float scale, ArrowSide side)
        {
            float tx = target.X - overlay.X;
            float ty = target.Y - overlay.Y;
            float tw = target.Width;
            float th = target.Height;

            float borderInset = 5.5f * scale;
            float bw = tw + borderInset * 2f;
            float bh = th + borderInset * 2f;
            float radius = 12f * scale;
            float maxRadius = Math.Min(bw, bh) / 4f;
            if (radius > maxRadius)
            {
                radius = maxRadius;
            }
            if (radius < 1f)
            {
                radius = 1f;
            }

            using (GraphicsPath path = CreateRoundedRectangle(tx - borderInset, ty - borderInset, bw, bh, radius))
            using (Pen outer = new Pen(OutlineColor, 7f * scale))
            using (Pen inner = new Pen(AccentColor, 3.5f * scale))
            {
                outer.LineJoin = LineJoin.Round;
                inner.LineJoin = LineJoin.Round;
                graphics.DrawPath(outer, path);
                graphics.DrawPath(inner, path);
            }

            float clearance = 11f * scale;
            float arrowLength = 16f * scale;
            float edge = 3f * scale;
            float x = tx + tw / 2f;
            float y = ty + th / 2f;
            PointF tip;
            PointF tail;

            if (side == ArrowSide.Top || side == ArrowSide.Bottom)
            {
                x = Clamp(x, 12f * scale, width - 12f * scale);
                if (side == ArrowSide.Top)
                {
                    tip = new PointF(x, ty - clearance);
                    tail = new PointF(x, Math.Max(edge, tip.Y - arrowLength));
                }
                else
                {
                    tip = new PointF(x, ty + th + clearance);
                    tail = new PointF(x, Math.Min(height - edge, tip.Y + arrowLength));
                }
            }
            else
            {
                y = Clamp(y, 12f * scale, height - 12f * scale);
                if (side == ArrowSide.Left)
                {
                    tip = new PointF(tx - clearance, y);
                    tail = new PointF(Math.Max(edge, tip.X - arrowLength), y);
                }
                else
                {
                    tip = new PointF(tx + tw + clearance, y);
                    tail = new PointF(Math.Min(width - edge, tip.X + arrowLength), y);
                }
            }

            DrawArrow(graphics, tip, tail, scale);
        }

        private static GraphicsPath CreateRoundedRectangle(float x, float y, float width, float height, float radius)
        {
            GraphicsPath path = new GraphicsPath();
            float diameter = radius * 2f;
            path.AddArc(x, y, diameter, diameter, 180f, 90f);
            path.AddArc(x + width - diameter, y, diameter, diameter, 270f, 90f);
            path.AddArc(x + width - diameter, y + height - diameter, diameter, diameter, 0f, 90f);
            path.AddArc(x, y + height - diameter, diameter, diameter, 90f, 90f);
            path.CloseFigure();
            return path;
        }

        private static void DrawArrow(Graphics graphics, PointF tip, PointF tail, float scale)
        {
            float dx = tip.X - tail.X;
            float dy = tip.Y - tail.Y;
            float length = (float)Math.Sqrt(dx * dx + dy * dy);
            if (length < 1f)
            {
                return;
            }

            float ux = dx / length;
            float uy = dy / length;
            float headLength = Math.Min(7.5f * scale, length);
            float headHalf = 5.5f * scale;
            PointF baseCenter = new PointF(tip.X - ux * headLength, tip.Y - uy * headLength);

            using (Pen darkShaft = new Pen(OutlineColor, 7.5f * scale))
            using (Pen brightShaft = new Pen(AccentColor, 3.5f * scale))
            {
                darkShaft.StartCap = LineCap.Round;
                darkShaft.EndCap = LineCap.Round;
                brightShaft.StartCap = LineCap.Round;
                brightShaft.EndCap = LineCap.Round;
                graphics.DrawLine(darkShaft, tail, baseCenter);
                graphics.DrawLine(brightShaft, tail, baseCenter);
            }

            float px = -uy;
            float py = ux;
            PointF[] triangle = new PointF[]
            {
                tip,
                new PointF(baseCenter.X + px * headHalf, baseCenter.Y + py * headHalf),
                new PointF(baseCenter.X - px * headHalf, baseCenter.Y - py * headHalf)
            };

            using (SolidBrush fill = new SolidBrush(AccentColor))
            using (Pen outline = new Pen(OutlineColor, 2.5f * scale))
            {
                outline.LineJoin = LineJoin.Round;
                graphics.FillPolygon(fill, triangle);
                graphics.DrawPolygon(outline, triangle);
            }
        }

        private static float Clamp(float value, float minimum, float maximum)
        {
            if (value < minimum)
            {
                return minimum;
            }
            if (value > maximum)
            {
                return maximum;
            }
            return value;
        }
    }

    internal sealed class HighlightOverlay : Form
    {
        private readonly PixelBounds targetBounds;
        private readonly PixelBounds overlayBounds;
        private readonly float scaleValue;
        private readonly ArrowSide arrowSide;

        public HighlightOverlay(PixelBounds target, PixelBounds overlay, float scale, ArrowSide side)
        {
            targetBounds = target;
            overlayBounds = overlay;
            scaleValue = scale;
            arrowSide = side;

            AutoScaleMode = AutoScaleMode.None;
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
        }

        protected override bool ShowWithoutActivation
        {
            get { return true; }
        }

        protected override CreateParams CreateParams
        {
            get
            {
                CreateParams cp = base.CreateParams;
                cp.ExStyle |= NativeMethods.WS_EX_LAYERED |
                    NativeMethods.WS_EX_TRANSPARENT |
                    NativeMethods.WS_EX_TOOLWINDOW |
                    NativeMethods.WS_EX_NOACTIVATE |
                    NativeMethods.WS_EX_TOPMOST;
                cp.Style &= ~NativeMethods.WS_VISIBLE;
                return cp;
            }
        }

        protected override void WndProc(ref Message message)
        {
            if (message.Msg == NativeMethods.WM_NCHITTEST)
            {
                message.Result = new IntPtr(NativeMethods.HTTRANSPARENT);
                return;
            }
            if (message.Msg == NativeMethods.WM_MOUSEACTIVATE)
            {
                message.Result = new IntPtr(NativeMethods.MA_NOACTIVATE);
                return;
            }
            if (message.Msg == NativeMethods.WM_DPICHANGED)
            {
                message.Result = IntPtr.Zero;
                return;
            }
            base.WndProc(ref message);
        }

        public void ShowAnnotation()
        {
            using (Bitmap bitmap = RenderBitmap())
            {
                IntPtr hwnd = Handle;
                ApplyBitmap(hwnd, bitmap, overlayBounds.X, overlayBounds.Y);
                if (!NativeMethods.SetWindowPos(
                    hwnd,
                    new IntPtr(-1),
                    overlayBounds.X,
                    overlayBounds.Y,
                    overlayBounds.Width,
                    overlayBounds.Height,
                    NativeMethods.SWP_NOACTIVATE | NativeMethods.SWP_SHOWWINDOW | NativeMethods.SWP_NOOWNERZORDER))
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }
            }
        }

        public void CloseWithoutActivation()
        {
            if (IsHandleCreated)
            {
                NativeMethods.ShowWindow(Handle, NativeMethods.SW_HIDE);
            }
        }

        private Bitmap RenderBitmap()
        {
            Bitmap bitmap = new Bitmap(overlayBounds.Width, overlayBounds.Height, PixelFormat.Format32bppArgb);
            try
            {
                using (Graphics graphics = Graphics.FromImage(bitmap))
                {
                    graphics.Clear(Color.Transparent);
                    graphics.SmoothingMode = SmoothingMode.AntiAlias;
                    graphics.PixelOffsetMode = PixelOffsetMode.HighQuality;
                    graphics.CompositingQuality = CompositingQuality.HighQuality;
                    AnnotationPainter.Draw(
                        graphics,
                        overlayBounds.Width,
                        overlayBounds.Height,
                        targetBounds,
                        overlayBounds,
                        scaleValue,
                        arrowSide);
                }
                return bitmap;
            }
            catch (Exception)
            {
                bitmap.Dispose();
                throw;
            }
        }

        internal static void ApplyBitmap(IntPtr hwnd, Bitmap bitmap, int x, int y)
        {
            int width = bitmap.Width;
            int height = bitmap.Height;
            int rowBytes = width * 4;
            BitmapData data = null;
            IntPtr hdcMem = IntPtr.Zero;
            IntPtr hBitmap = IntPtr.Zero;
            IntPtr oldBitmap = IntPtr.Zero;

            try
            {
                data = bitmap.LockBits(
                    new Rectangle(0, 0, width, height),
                    ImageLockMode.ReadOnly,
                    PixelFormat.Format32bppArgb);

                hdcMem = NativeMethods.CreateCompatibleDC(IntPtr.Zero);
                if (hdcMem == IntPtr.Zero)
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }

                NativeMethods.BITMAPINFO bmi = new NativeMethods.BITMAPINFO();
                bmi.bmiHeader.biSize = (uint)Marshal.SizeOf(typeof(NativeMethods.BITMAPINFOHEADER));
                bmi.bmiHeader.biWidth = width;
                bmi.bmiHeader.biHeight = -height;
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = 0;

                IntPtr bits;
                hBitmap = NativeMethods.CreateDIBSection(hdcMem, ref bmi, 0, out bits, IntPtr.Zero, 0);
                if (hBitmap == IntPtr.Zero)
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }

                oldBitmap = NativeMethods.SelectObject(hdcMem, hBitmap);
                if (oldBitmap == IntPtr.Zero)
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }

                byte[] row = new byte[Math.Abs(data.Stride)];
                int stride = data.Stride;
                for (int memoryRow = 0; memoryRow < height; memoryRow++)
                {
                    IntPtr rowPtr = IntPtr.Add(data.Scan0, memoryRow * stride);
                    Marshal.Copy(rowPtr, row, 0, rowBytes);
                    for (int offset = 0; offset < rowBytes; offset += 4)
                    {
                        int alpha = row[offset + 3];
                        row[offset] = (byte)((row[offset] * alpha + 127) / 255);
                        row[offset + 1] = (byte)((row[offset + 1] * alpha + 127) / 255);
                        row[offset + 2] = (byte)((row[offset + 2] * alpha + 127) / 255);
                    }
                    int logicalRow = stride < 0 ? height - 1 - memoryRow : memoryRow;
                    Marshal.Copy(row, 0, IntPtr.Add(bits, logicalRow * rowBytes), rowBytes);
                }

                bitmap.UnlockBits(data);
                data = null;

                NativeMethods.POINT destination = new NativeMethods.POINT();
                destination.X = x;
                destination.Y = y;
                NativeMethods.POINT source = new NativeMethods.POINT();
                NativeMethods.SIZE size = new NativeMethods.SIZE();
                size.Width = width;
                size.Height = height;
                NativeMethods.BLENDFUNCTION blend = new NativeMethods.BLENDFUNCTION();
                blend.BlendOp = 0;
                blend.BlendFlags = 0;
                blend.SourceConstantAlpha = 255;
                blend.AlphaFormat = 1;

                if (!NativeMethods.UpdateLayeredWindow(
                    hwnd,
                    IntPtr.Zero,
                    ref destination,
                    ref size,
                    hdcMem,
                    ref source,
                    0,
                    ref blend,
                    NativeMethods.ULW_ALPHA))
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }
            }
            finally
            {
                if (data != null)
                {
                    try
                    {
                        bitmap.UnlockBits(data);
                    }
                    catch (Exception) { }
                }
                if (oldBitmap != IntPtr.Zero && hdcMem != IntPtr.Zero)
                {
                    NativeMethods.SelectObject(hdcMem, oldBitmap);
                }
                if (hBitmap != IntPtr.Zero)
                {
                    NativeMethods.DeleteObject(hBitmap);
                }
                if (hdcMem != IntPtr.Zero)
                {
                    NativeMethods.DeleteDC(hdcMem);
                }
            }
        }
    }

    internal static class GuideSelfTest
    {
        private const int QueryTimeoutMs = 6000;

        public static bool Run()
        {
            try
            {
                if (!RunPureChecks())
                {
                    return false;
                }
                return RunWindowChecks();
            }
            catch (Exception)
            {
                return false;
            }
        }

        private static bool RunPureChecks()
        {
            string query;
            if (!ControlQuery.TryNormalize("保存", out query) || query != "保存")
            {
                return false;
            }
            if (!ControlQuery.TryNormalize("\uFEFF  保存  ", out query) || query != "保存")
            {
                return false;
            }
            if (!ControlQuery.TryNormalize(new string('a', 60), out query) || query.Length != 60)
            {
                return false;
            }
            if (ControlQuery.TryNormalize(new string('a', 61), out query) ||
                ControlQuery.TryNormalize("   ", out query) ||
                ControlQuery.TryNormalize(null, out query) ||
                ControlQuery.TryNormalize("a\nb", out query))
            {
                return false;
            }

            MatchAccumulator exact = new MatchAccumulator("Save");
            exact.Add(Candidate("Save", UiControlKind.Button, true, false, 11, 22, 88, 33));
            MatchResult result = exact.Complete();
            if (result.Status != GuideStatus.Found || result.Bounds.X != 11 || result.Bounds.Y != 22 ||
                result.Bounds.Width != 88 || result.Bounds.Height != 33)
            {
                return false;
            }

            MatchAccumulator priority = new MatchAccumulator("Save");
            priority.Add(Candidate("Save As", UiControlKind.Button, true, false, 1, 1, 50, 20));
            priority.Add(Candidate("Save", UiControlKind.MenuItem, true, false, 7, 8, 60, 22));
            result = priority.Complete();
            if (result.Status != GuideStatus.Found || result.Bounds.X != 7 || result.Bounds.Width != 60)
            {
                return false;
            }

            MatchAccumulator substring = new MatchAccumulator("Save");
            substring.Add(Candidate("Save As", UiControlKind.Button, true, false, 33, 44, 55, 20));
            result = substring.Complete();
            if (result.Status != GuideStatus.Found || result.Bounds.X != 33)
            {
                return false;
            }

            MatchAccumulator ambiguous = new MatchAccumulator("Save");
            ambiguous.Add(Candidate("Save As", UiControlKind.Button, true, false, 1, 1, 20, 20));
            ambiguous.Add(Candidate("Save All", UiControlKind.Button, true, false, 2, 2, 20, 20));
            if (ambiguous.Complete().Status != GuideStatus.Ambiguous)
            {
                return false;
            }

            MatchAccumulator duplicateExact = new MatchAccumulator("Save");
            duplicateExact.Add(Candidate("Save", UiControlKind.Button, true, false, 1, 1, 20, 20));
            duplicateExact.Add(Candidate("Save", UiControlKind.Button, true, false, 2, 2, 20, 20));
            duplicateExact.Add(Candidate("Save As", UiControlKind.Button, true, false, 3, 3, 20, 20));
            if (duplicateExact.Complete().Status != GuideStatus.Ambiguous)
            {
                return false;
            }

            MatchAccumulator filtered = new MatchAccumulator("隐藏");
            filtered.Add(Candidate("隐藏", UiControlKind.Button, false, false, 1, 1, 20, 20));
            filtered.Add(Candidate("隐藏", UiControlKind.CheckBox, true, true, 1, 1, 20, 20));
            filtered.Add(Candidate("隐藏", (UiControlKind)99, true, false, 1, 1, 20, 20));
            filtered.Add(Candidate("隐藏", UiControlKind.RadioButton, true, false, 1, 1, 0, 20));
            filtered.Add(Candidate("   ", UiControlKind.Hyperlink, true, false, 1, 1, 20, 20));
            if (filtered.Complete().Status != GuideStatus.Missing)
            {
                return false;
            }

            MatchAccumulator ignored = new MatchAccumulator("NeverThere");
            ignored.Add(Candidate("Save", UiControlKind.Button, true, false, 1, 1, 20, 20));
            if (ignored.Complete().Status != GuideStatus.Missing)
            {
                return false;
            }

            MatchAccumulator caseInsensitive = new MatchAccumulator("save");
            caseInsensitive.Add(Candidate("Save", UiControlKind.Button, true, false, 1, 2, 30, 40));
            if (caseInsensitive.Complete().Status != GuideStatus.Found)
            {
                return false;
            }

            foreach (object item in Enum.GetValues(typeof(UiControlKind)))
            {
                UiControlKind kind = (UiControlKind)item;
                MatchAccumulator kindCheck = new MatchAccumulator(kind.ToString());
                kindCheck.Add(Candidate(kind.ToString(), kind, true, false, 1, 2, 30, 40));
                if (kindCheck.Complete().Status != GuideStatus.Found)
                {
                    return false;
                }
            }

            return true;
        }

        private static bool RunWindowChecks()
        {
            SelfTestForm form = null;
            try
            {
                form = new SelfTestForm();
                form.Build();
                form.Show();
                Application.DoEvents();
                Thread.Sleep(50);
                Application.DoEvents();

                IntPtr hwnd = form.Handle;
                if (!NativeMethods.IsWindowVisible(hwnd))
                {
                    return false;
                }

                var job = new UiaSearchJob(hwnd, "GuideSelfTestSave", true);
                job.Start();
                var stopwatch = Stopwatch.StartNew();
                while (!job.IsCompleted && stopwatch.ElapsedMilliseconds < QueryTimeoutMs)
                {
                    Application.DoEvents();
                    Thread.Sleep(1);
                }
                MatchResult first;
                if (!job.TryWait(100, out first) || first.Status != GuideStatus.Found) return false;
                // Self-tests draw only around a control in our own non-activating form.
                AnnotationRunner.Show(first.Bounds, DisplayMetrics.Read(hwnd), 160);
                List<ControlSnapshot> snapshot = job.TestSnapshot;
                return CheckQuery(snapshot, "GuideSelfTestSave", GuideStatus.Found) &&
                    CheckQuery(snapshot, "GuideSelfTestSaveAs", GuideStatus.Found) &&
                    CheckQuery(snapshot, "SaveAs", GuideStatus.Found) &&
                    CheckQuery(snapshot, "guideselftestsaveas", GuideStatus.Found) &&
                    CheckQuery(snapshot, "GuideSelfTestDuplicate", GuideStatus.Ambiguous) &&
                    CheckQuery(snapshot, "Duplicate", GuideStatus.Ambiguous) &&
                    CheckQuery(snapshot, "GuideSelfTestUniqueCheck", GuideStatus.Found) &&
                    CheckQuery(snapshot, "GuideSelfTestHidden", GuideStatus.Missing) &&
                    CheckQuery(snapshot, "GuideSelfTestNeverPresent", GuideStatus.Missing);
            }
            finally
            {
                if (form != null)
                {
                    try
                    {
                        if (form.Visible)
                        {
                            form.Hide();
                        }
                    }
                    catch (Exception) { }
                    form.Dispose();
                }
                Application.DoEvents();
            }
        }

        private static bool CheckQuery(List<ControlSnapshot> snapshot, string query, GuideStatus expected)
        {
            var matcher = new MatchAccumulator(query);
            foreach (ControlSnapshot item in snapshot) matcher.Add(item);
            return matcher.Complete().Status == expected;
        }

        private static ControlSnapshot Candidate(string name, UiControlKind kind, bool visible, bool password, int x, int y, int width, int height)
        {
            return new ControlSnapshot(kind, name, visible, password, new PixelBounds(x, y, width, height));
        }

        private sealed class SelfTestForm : Form
        {
            public SelfTestForm()
            {
                AutoScaleMode = AutoScaleMode.None;
                FormBorderStyle = FormBorderStyle.None;
                ShowInTaskbar = false;
                StartPosition = FormStartPosition.Manual;
                Location = new Point(40, 40);
                Size = new Size(470, 260);
                BackColor = SystemColors.Control;
            }

            protected override bool ShowWithoutActivation
            {
                get { return true; }
            }

            protected override CreateParams CreateParams
            {
                get
                {
                    CreateParams cp = base.CreateParams;
                    cp.ExStyle |= NativeMethods.WS_EX_TOOLWINDOW | NativeMethods.WS_EX_NOACTIVATE;
                    return cp;
                }
            }

            protected override void WndProc(ref Message message)
            {
                if (message.Msg == NativeMethods.WM_MOUSEACTIVATE)
                {
                    message.Result = new IntPtr(NativeMethods.MA_NOACTIVATE);
                    return;
                }
                if (message.Msg == NativeMethods.WM_DPICHANGED)
                {
                    message.Result = IntPtr.Zero;
                    return;
                }
                base.WndProc(ref message);
            }

            public void Build()
            {
                Controls.Add(MakeButton("GuideSelfTestSave", 20, 16, true));
                Controls.Add(MakeButton("GuideSelfTestSaveAs", 20, 56, true));
                Controls.Add(MakeButton("GuideSelfTestDuplicate", 20, 96, true));
                Controls.Add(MakeButton("GuideSelfTestDuplicate", 20, 136, true));
                Controls.Add(MakeButton("GuideSelfTestHidden", 20, 176, false));

                CheckBox checkBox = new CheckBox();
                checkBox.Text = "GuideSelfTestUniqueCheck";
                checkBox.Location = new Point(240, 16);
                checkBox.Size = new Size(210, 28);
                Controls.Add(checkBox);

                TextBox disallowed = new TextBox();
                disallowed.AccessibleName = "GuideSelfTestUniqueCheck";
                disallowed.Text = "ignored";
                disallowed.Location = new Point(240, 56);
                disallowed.Size = new Size(190, 24);
                Controls.Add(disallowed);

                Label note = new Label();
                note.Text = "SkyRise isolated UIA self-test";
                note.AutoSize = true;
                note.Location = new Point(240, 100);
                Controls.Add(note);
            }

            private static Button MakeButton(string text, int x, int y, bool visible)
            {
                Button button = new Button();
                button.Text = text;
                button.Location = new Point(x, y);
                button.Size = new Size(190, 30);
                button.Visible = visible;
                return button;
            }
        }
    }

    internal static class NativeMethods
    {
        public const uint GA_ROOT = 2;
        public const uint MONITOR_DEFAULTTONEAREST = 2;
        public const int MDT_EFFECTIVE_DPI = 0;
        public const int ULW_ALPHA = 2;

        public const int WS_EX_TOPMOST = 0x00000008;
        public const int WS_EX_TRANSPARENT = 0x00000020;
        public const int WS_EX_TOOLWINDOW = 0x00000080;
        public const int WS_EX_LAYERED = 0x00080000;
        public const int WS_EX_NOACTIVATE = 0x08000000;
        public const int WS_VISIBLE = 0x10000000;

        public const int SWP_NOACTIVATE = 0x0010;
        public const int SWP_SHOWWINDOW = 0x0040;
        public const int SWP_NOOWNERZORDER = 0x0200;
        public const int SW_HIDE = 0;

        public const int WM_NCHITTEST = 0x0084;
        public const int HTTRANSPARENT = -1;
        public const int WM_MOUSEACTIVATE = 0x0021;
        public const int MA_NOACTIVATE = 3;
        public const int WM_DPICHANGED = 0x02E0;

        [StructLayout(LayoutKind.Sequential)]
        public struct POINT
        {
            public int X;
            public int Y;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct RECT
        {
            public int Left;
            public int Top;
            public int Right;
            public int Bottom;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct SIZE
        {
            public int Width;
            public int Height;
        }

        [StructLayout(LayoutKind.Sequential, Pack = 1)]
        public struct BLENDFUNCTION
        {
            public byte BlendOp;
            public byte BlendFlags;
            public byte SourceConstantAlpha;
            public byte AlphaFormat;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct BITMAPINFOHEADER
        {
            public uint biSize;
            public int biWidth;
            public int biHeight;
            public ushort biPlanes;
            public ushort biBitCount;
            public uint biCompression;
            public uint biSizeImage;
            public int biXPelsPerMeter;
            public int biYPelsPerMeter;
            public uint biClrUsed;
            public uint biClrImportant;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct RGBQUAD
        {
            public byte rgbBlue;
            public byte rgbGreen;
            public byte rgbRed;
            public byte rgbReserved;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct BITMAPINFO
        {
            public BITMAPINFOHEADER bmiHeader;
            public RGBQUAD bmiColors;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct MONITORINFO
        {
            public int cbSize;
            public RECT rcMonitor;
            public RECT rcWork;
            public uint dwFlags;
        }

        [DllImport("user32.dll")]
        public static extern IntPtr GetAncestor(IntPtr hwnd, uint gaFlags);

        [DllImport("user32.dll")]
        public static extern bool IsWindow(IntPtr hwnd);

        [DllImport("user32.dll")]
        public static extern bool IsWindowVisible(IntPtr hwnd);

        [DllImport("user32.dll")]
        public static extern bool IsIconic(IntPtr hwnd);

        [DllImport("user32.dll")]
        public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);

        [DllImport("user32.dll")]
        public static extern IntPtr GetDesktopWindow();

        [DllImport("user32.dll")]
        public static extern IntPtr GetShellWindow();

        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        public static extern int GetClassName(IntPtr hwnd, StringBuilder className, int maxCount);

        [DllImport("user32.dll")]
        public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);

        [DllImport("kernel32.dll")]
        public static extern uint GetCurrentProcessId();

        [DllImport("user32.dll")]
        public static extern bool SetWindowPos(IntPtr hwnd, IntPtr insertAfter, int x, int y, int width, int height, int flags);

        [DllImport("user32.dll")]
        public static extern bool ShowWindow(IntPtr hwnd, int command);

        [DllImport("user32.dll", SetLastError = true)]
        public static extern bool UpdateLayeredWindow(
            IntPtr hwnd,
            IntPtr hdcDst,
            ref POINT destination,
            ref SIZE size,
            IntPtr hdcSrc,
            ref POINT source,
            int colorKey,
            ref BLENDFUNCTION blend,
            int flags);

        [DllImport("user32.dll", SetLastError = true)]
        public static extern bool SetProcessDpiAwarenessContext(IntPtr context);

        [DllImport("user32.dll")]
        public static extern bool SetProcessDPIAware();

        [DllImport("shcore.dll")]
        public static extern int SetProcessDpiAwareness(int awareness);

        [DllImport("shcore.dll")]
        public static extern int GetDpiForMonitor(IntPtr monitor, int dpiType, out uint dpiX, out uint dpiY);

        [DllImport("user32.dll")]
        public static extern uint GetDpiForWindow(IntPtr hwnd);

        [DllImport("user32.dll")]
        public static extern IntPtr MonitorFromWindow(IntPtr hwnd, uint flags);

        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        public static extern bool GetMonitorInfo(IntPtr monitor, ref MONITORINFO info);

        [DllImport("gdi32.dll", SetLastError = true)]
        public static extern IntPtr CreateCompatibleDC(IntPtr hdc);

        [DllImport("gdi32.dll", SetLastError = true)]
        public static extern bool DeleteDC(IntPtr hdc);

        [DllImport("gdi32.dll", SetLastError = true)]
        public static extern IntPtr SelectObject(IntPtr hdc, IntPtr hObject);

        [DllImport("gdi32.dll", SetLastError = true)]
        public static extern bool DeleteObject(IntPtr hObject);

        [DllImport("gdi32.dll", SetLastError = true)]
        public static extern IntPtr CreateDIBSection(
            IntPtr hdc,
            ref BITMAPINFO bitmapInfo,
            uint usage,
            out IntPtr bits,
            IntPtr section,
            uint offset);
    }
}
