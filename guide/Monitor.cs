using System;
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
    internal enum WatchState
    {
        Selecting,
        Found,
        Missing,
        Ambiguous,
        Unsupported,
        Ended,
        Applied,
        Stale,
        Unknown,
        Error
    }

    internal sealed class WatchObservation
    {
        public WatchState State;
        public UiControlKind Kind;
        public bool Enabled;
        public bool HasTogglePattern;
        public bool HasRawToggleState;
        public ToggleState RawToggleState;
        public bool? Checked;
        public PixelBounds Bounds;
        public PixelBounds WindowBounds;
        public string Identity;
        internal AutomationElement Element;

        public static WatchObservation Of(WatchState state)
        {
            WatchObservation observation = new WatchObservation();
            observation.State = state;
            observation.Checked = null;
            return observation;
        }
    }

    internal sealed class WatchView
    {
        public WatchState State;
        public long Rev;
        public UiControlKind Kind;
        public bool Enabled;
        public bool HasTogglePattern;
        public bool HasRawToggleState;
        public ToggleState RawToggleState;
        public bool? Checked;
        public bool CanToggle;
        public PixelBounds Bounds;
        public PixelBounds WindowBounds;
        public string Identity;
        public bool IdentityStable;

        public WatchView Clone()
        {
            WatchView copy = new WatchView();
            copy.State = State;
            copy.Rev = Rev;
            copy.Kind = Kind;
            copy.Enabled = Enabled;
            copy.HasTogglePattern = HasTogglePattern;
            copy.HasRawToggleState = HasRawToggleState;
            copy.RawToggleState = RawToggleState;
            copy.Checked = Checked;
            copy.CanToggle = CanToggle;
            copy.Bounds = Bounds;
            copy.WindowBounds = WindowBounds;
            copy.Identity = Identity;
            copy.IdentityStable = IdentityStable;
            return copy;
        }

        public bool SameObservation(WatchView other)
        {
            if (other == null || State != other.State)
            {
                return false;
            }
            if (State != WatchState.Found)
            {
                return true;
            }
            return Kind == other.Kind &&
                Enabled == other.Enabled &&
                HasTogglePattern == other.HasTogglePattern &&
                HasRawToggleState == other.HasRawToggleState &&
                (!HasRawToggleState || RawToggleState == other.RawToggleState) &&
                WatchUtil.SameNullableBool(Checked, other.Checked) &&
                CanToggle == other.CanToggle &&
                WatchUtil.SameBounds(Bounds, other.Bounds) &&
                WatchUtil.SameBounds(WindowBounds, other.WindowBounds) &&
                string.Equals(Identity, other.Identity, StringComparison.Ordinal) &&
                IdentityStable == other.IdentityStable;
        }
    }

    internal sealed class WatchTracker
    {
        private string previousIdentity;

        public WatchView Update(WatchObservation observation, long revision)
        {
            WatchView view = new WatchView();
            view.State = observation.State;
            view.Rev = revision;
            view.Checked = null;
            if (observation.State != WatchState.Found)
            {
                previousIdentity = null;
                return view;
            }

            view.Kind = observation.Kind;
            view.Enabled = observation.Enabled;
            view.HasTogglePattern = observation.HasTogglePattern;
            view.HasRawToggleState = observation.HasRawToggleState;
            view.RawToggleState = observation.RawToggleState;
            view.Bounds = observation.Bounds;
            view.WindowBounds = observation.WindowBounds;
            view.Checked = observation.Kind == UiControlKind.CheckBox ? observation.Checked : null;

            bool hasIdentity = !string.IsNullOrEmpty(observation.Identity);
            view.Identity = observation.Identity;
            if (hasIdentity)
            {
                view.IdentityStable = !string.IsNullOrEmpty(previousIdentity) &&
                    string.Equals(previousIdentity, observation.Identity, StringComparison.Ordinal);
                previousIdentity = observation.Identity;
            }
            else
            {
                view.IdentityStable = false;
                previousIdentity = null;
            }

            view.CanToggle = observation.Kind == UiControlKind.CheckBox &&
                observation.Enabled &&
                observation.HasTogglePattern &&
                observation.HasRawToggleState && view.Checked.HasValue &&
                view.IdentityStable;
            return view;
        }
    }

    internal static class WatchUtil
    {
        public static bool SameBounds(PixelBounds left, PixelBounds right)
        {
            return left.X == right.X &&
                left.Y == right.Y &&
                left.Width == right.Width &&
                left.Height == right.Height;
        }

        public static bool SameNullableBool(bool? left, bool? right)
        {
            return left.HasValue == right.HasValue && (!left.HasValue || left.Value == right.Value);
        }
    }

    internal sealed class WatchProtocol
    {
        private const string SelectingLine = "{\"state\":\"selecting\",\"rev\":0}";
        private readonly object gate = new object();
        private Stream output;

        public WatchProtocol()
        {
            try
            {
                output = Console.OpenStandardOutput();
            }
            catch (Exception)
            {
                output = null;
            }
        }

        public void WriteSelecting()
        {
            WriteLine(SelectingLine);
        }

        public bool WriteLine(string line)
        {
            if (line == null)
            {
                return false;
            }
            lock (gate)
            {
                if (output == null)
                {
                    return false;
                }
                try
                {
                    byte[] bytes = Encoding.ASCII.GetBytes(line + "\n");
                    output.Write(bytes, 0, bytes.Length);
                    output.Flush();
                    return true;
                }
                catch (Exception)
                {
                    return false;
                }
            }
        }

        public void Close()
        {
            lock (gate)
            {
                if (output != null)
                {
                    try
                    {
                        output.Dispose();
                    }
                    catch (Exception) { }
                    output = null;
                }
            }
        }

        public static string FormatState(WatchState state, long revision)
        {
            return "{\"state\":\"" + StateName(state) + "\",\"rev\":" +
                revision.ToString(CultureInfo.InvariantCulture) + "}";
        }

        public static string FormatFound(string stateName, long revision, UiControlKind kind, bool? isChecked, bool canToggle)
        {
            string checkedText = !isChecked.HasValue ? "null" : (isChecked.Value ? "true" : "false");
            return "{\"state\":\"" + stateName + "\",\"rev\":" +
                revision.ToString(CultureInfo.InvariantCulture) +
                ",\"kind\":\"" + KindName(kind) +
                "\",\"checked\":" + checkedText +
                ",\"canToggle\":" + (canToggle ? "true" : "false") + "}";
        }

        public static string StateName(WatchState state)
        {
            switch (state)
            {
                case WatchState.Selecting: return "selecting";
                case WatchState.Found: return "found";
                case WatchState.Missing: return "missing";
                case WatchState.Ambiguous: return "ambiguous";
                case WatchState.Unsupported: return "unsupported";
                case WatchState.Ended: return "ended";
                case WatchState.Applied: return "applied";
                case WatchState.Stale: return "stale";
                case WatchState.Unknown: return "unknown";
                default: return "error";
            }
        }

        public static string KindName(UiControlKind kind)
        {
            switch (kind)
            {
                case UiControlKind.Button: return "button";
                case UiControlKind.MenuItem: return "menu";
                case UiControlKind.TabItem: return "tab";
                case UiControlKind.CheckBox: return "checkbox";
                case UiControlKind.RadioButton: return "radio";
                case UiControlKind.Hyperlink: return "link";
                default: return "button";
            }
        }
    }

    internal enum WatchInputKind
    {
        Query,
        Command,
        Eof,
        Error
    }

    internal sealed class WatchInputEvent
    {
        public WatchInputKind Kind;
        public string Text;
        public bool HadBom;

        public WatchInputEvent(WatchInputKind kind, string text, bool hadBom)
        {
            Kind = kind;
            Text = text;
            HadBom = hadBom;
        }
    }

    internal sealed class WatchInput
    {
        private const int MaxQueryBytes = 512;
        private const int MaxCommandBytes = 128;
        private readonly object gate = new object();
        private readonly Queue<WatchInputEvent> queue = new Queue<WatchInputEvent>();

        public void Start()
        {
            Thread thread = new Thread(ReadLoop);
            thread.IsBackground = true;
            thread.Name = "SkyRiseWatchInput";
            thread.Start();
        }

        public bool TryDequeue(out WatchInputEvent value)
        {
            lock (gate)
            {
                if (queue.Count == 0)
                {
                    value = null;
                    return false;
                }
                value = queue.Dequeue();
                return true;
            }
        }

        private void Enqueue(WatchInputEvent value)
        {
            lock (gate)
            {
                queue.Enqueue(value);
            }
        }

        private void ReadLoop()
        {
            try
            {
                Stream input = Console.OpenStandardInput();
                bool first = true;
                while (true)
                {
                    int limit = first ? MaxQueryBytes : MaxCommandBytes;
                    byte[] buffer = new byte[limit];
                    int count = 0;
                    bool tooLong = false;
                    bool sawAny = false;
                    bool eof = false;
                    while (true)
                    {
                        int value;
                        try
                        {
                            value = input.ReadByte();
                        }
                        catch (Exception)
                        {
                            Enqueue(new WatchInputEvent(WatchInputKind.Eof, null, false));
                            return;
                        }
                        if (value < 0)
                        {
                            eof = true;
                            break;
                        }
                        sawAny = true;
                        if (value == '\n')
                        {
                            break;
                        }
                        if (count < limit)
                        {
                            buffer[count++] = (byte)value;
                        }
                        else
                        {
                            tooLong = true;
                        }
                    }

                    if (!sawAny && eof)
                    {
                        Enqueue(new WatchInputEvent(WatchInputKind.Eof, null, false));
                        return;
                    }
                    if (tooLong)
                    {
                        Enqueue(new WatchInputEvent(WatchInputKind.Error, null, false));
                        return;
                    }
                    if (count > 0 && buffer[count - 1] == 13)
                    {
                        count--;
                    }

                    if (first)
                    {
                        bool hadBom = count >= 3 &&
                            buffer[0] == 0xEF && buffer[1] == 0xBB && buffer[2] == 0xBF;
                        string text;
                        bool decoded = TryDecodeUtf8(buffer, count, out text);
                        Enqueue(new WatchInputEvent(
                            decoded ? WatchInputKind.Query : WatchInputKind.Error,
                            text,
                            hadBom));
                        first = false;
                    }
                    else
                    {
                        string text;
                        bool decoded = TryDecodeAscii(buffer, count, out text);
                        Enqueue(new WatchInputEvent(
                            decoded ? WatchInputKind.Command : WatchInputKind.Error,
                            text,
                            false));
                    }

                    if (eof)
                    {
                        Enqueue(new WatchInputEvent(WatchInputKind.Eof, null, false));
                        return;
                    }
                }
            }
            catch (Exception)
            {
                Enqueue(new WatchInputEvent(WatchInputKind.Eof, null, false));
            }
        }

        private static bool TryDecodeUtf8(byte[] buffer, int count, out string text)
        {
            try
            {
                text = new UTF8Encoding(false, true).GetString(buffer, 0, count);
                return true;
            }
            catch (DecoderFallbackException)
            {
                text = null;
                return false;
            }
        }

        private static bool TryDecodeAscii(byte[] buffer, int count, out string text)
        {
            StringBuilder builder = new StringBuilder(count);
            for (int i = 0; i < count; i++)
            {
                byte value = buffer[i];
                if (value < 0x20 || value > 0x7E)
                {
                    text = null;
                    return false;
                }
                builder.Append((char)value);
            }
            text = builder.ToString();
            return true;
        }
    }

    internal static class WatchCommand
    {
        public static bool IsStop(string line)
        {
            return line != null && string.Equals(line.Trim(), "stop", StringComparison.Ordinal);
        }

        public static bool TryParseToggle(string line, out long revision)
        {
            revision = 0;
            if (line == null)
            {
                return false;
            }
            string value = line.Trim();
            if (!value.StartsWith("toggle ", StringComparison.Ordinal))
            {
                return false;
            }
            string digits = value.Substring(7);
            if (digits.Length == 0 || digits.Length > 18)
            {
                return false;
            }
            for (int i = 0; i < digits.Length; i++)
            {
                if (digits[i] < '0' || digits[i] > '9')
                {
                    return false;
                }
            }
            return long.TryParse(digits, NumberStyles.None, CultureInfo.InvariantCulture, out revision);
        }
    }

    internal static class WatchTogglePolicy
    {
        public static bool CanRequestToggle(WatchView view, long currentRevision, long requestedRevision)
        {
            return view != null &&
                currentRevision > 0 &&
                requestedRevision > 0 &&
                currentRevision == requestedRevision &&
                view.Rev == currentRevision &&
                view.State == WatchState.Found &&
                view.Kind == UiControlKind.CheckBox &&
                view.Enabled &&
                view.HasTogglePattern &&
                view.HasRawToggleState && view.Checked.HasValue &&
                view.CanToggle &&
                view.IdentityStable &&
                !string.IsNullOrEmpty(view.Identity);
        }
    }

    internal sealed class WatchToggleInvocation
    {
        public volatile bool Invoked;
        public volatile bool Cancelled;
    }

    internal sealed class WatchOverlay : Form
    {
        private const int PaddingDip = 30;
        private const long MaxOverlayPixels = 16000000L;

        private struct OverlayLayout
        {
            public PixelBounds Target;
            public PixelBounds Overlay;
            public float Scale;
            public ArrowSide Arrow;

            public bool Same(OverlayLayout other)
            {
                return WatchUtil.SameBounds(Target, other.Target) &&
                    WatchUtil.SameBounds(Overlay, other.Overlay) &&
                    Scale == other.Scale &&
                    Arrow == other.Arrow;
            }
        }

        private bool visibleOverlay;
        private bool hasRendered;
        private OverlayLayout renderedLayout;

        public WatchOverlay()
        {
            AutoScaleMode = AutoScaleMode.None;
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
        }

        public bool IsOverlayVisible
        {
            get { return visibleOverlay; }
        }

        public PixelBounds LastOverlayBounds
        {
            get { return renderedLayout.Overlay; }
        }

        public PixelBounds LastTargetBounds
        {
            get { return renderedLayout.Target; }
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

        public bool UpdateHighlight(PixelBounds target, MonitorMetrics metrics)
        {
            OverlayLayout layout;
            if (!TryCreateLayout(target, metrics, out layout))
            {
                HideOverlay();
                return false;
            }

            bool layoutChanged = !hasRendered || !renderedLayout.Same(layout);
            if (layoutChanged)
            {
                using (Bitmap bitmap = RenderBitmap(layout))
                {
                    IntPtr hwnd = Handle;
                    HighlightOverlay.ApplyBitmap(hwnd, bitmap, layout.Overlay.X, layout.Overlay.Y);
                }
                renderedLayout = layout;
                hasRendered = true;
            }

            bool wasVisible = visibleOverlay;
            int flags = NativeMethods.SWP_NOACTIVATE | NativeMethods.SWP_NOOWNERZORDER;
            if (!wasVisible)
            {
                flags |= NativeMethods.SWP_SHOWWINDOW;
            }
            if (!wasVisible || layoutChanged)
            {
                if (!NativeMethods.SetWindowPos(
                    Handle,
                    new IntPtr(-1),
                    layout.Overlay.X,
                    layout.Overlay.Y,
                    layout.Overlay.Width,
                    layout.Overlay.Height,
                    flags))
                {
                    return false;
                }
            }
            visibleOverlay = true;
            return true;
        }

        public void HideOverlay()
        {
            if (visibleOverlay && IsHandleCreated)
            {
                NativeMethods.ShowWindow(Handle, NativeMethods.SW_HIDE);
            }
            visibleOverlay = false;
        }

        public void DestroyOverlay()
        {
            HideOverlay();
            if (!IsDisposed)
            {
                Dispose();
            }
            visibleOverlay = false;
            hasRendered = false;
        }

        private static Bitmap RenderBitmap(OverlayLayout layout)
        {
            Bitmap bitmap = new Bitmap(
                layout.Overlay.Width,
                layout.Overlay.Height,
                PixelFormat.Format32bppArgb);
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
                        layout.Overlay.Width,
                        layout.Overlay.Height,
                        layout.Target,
                        layout.Overlay,
                        layout.Scale,
                        layout.Arrow);
                }
                return bitmap;
            }
            catch (Exception)
            {
                bitmap.Dispose();
                throw;
            }
        }

        private static bool TryCreateLayout(PixelBounds target, MonitorMetrics metrics, out OverlayLayout layout)
        {
            layout = new OverlayLayout();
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
            int x;
            int y;
            int width;
            int height;
            try
            {
                x = checked(target.X - pad);
                y = checked(target.Y - pad);
                width = checked(target.Width + pad * 2);
                height = checked(target.Height + pad * 2);
            }
            catch (OverflowException)
            {
                return false;
            }

            if (width <= 0 || height <= 0 || width > 16384 || height > 16384 ||
                (long)width * height > MaxOverlayPixels)
            {
                return false;
            }

            layout.Target = target;
            layout.Overlay = new PixelBounds(x, y, width, height);
            layout.Scale = scale;
            layout.Arrow = ChooseArrowSide(target, metrics, scale);
            return true;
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

    internal static class UiaWatchObserver
    {
        private sealed class Candidate
        {
            public AutomationElement Element;
            public UiControlKind Kind;
            public string Name;
            public PixelBounds Bounds;
            public bool Enabled;
        }

        public static bool IsBoundWindowValid(IntPtr rootHandle, uint expectedProcessId)
        {
            if (rootHandle == IntPtr.Zero || expectedProcessId == 0 || expectedProcessId == uint.MaxValue)
            {
                return false;
            }
            if (!NativeMethods.IsWindow(rootHandle) ||
                !NativeMethods.IsWindowVisible(rootHandle) ||
                NativeMethods.IsIconic(rootHandle))
            {
                return false;
            }
            uint processId;
            return NativeMethods.GetWindowThreadProcessId(rootHandle, out processId) != 0 &&
                processId == expectedProcessId;
        }

        public static WatchObservation Observe(IntPtr rootHandle, uint expectedProcessId, string query, bool keepElement)
        {
            if (!IsBoundWindowValid(rootHandle, expectedProcessId))
            {
                return WatchObservation.Of(WatchState.Unsupported);
            }

            NativeMethods.RECT windowRect;
            if (!NativeMethods.GetWindowRect(rootHandle, out windowRect) ||
                windowRect.Right <= windowRect.Left || windowRect.Bottom <= windowRect.Top)
            {
                return WatchObservation.Of(WatchState.Unsupported);
            }
            PixelBounds windowBounds = new PixelBounds(
                windowRect.Left,
                windowRect.Top,
                windowRect.Right - windowRect.Left,
                windowRect.Bottom - windowRect.Top);

            AutomationElement root;
            try
            {
                root = AutomationElement.FromHandle(rootHandle);
            }
            catch (Exception)
            {
                return WatchObservation.Of(WatchState.Unsupported);
            }
            if (root == null)
            {
                return WatchObservation.Of(WatchState.Unsupported);
            }

            AutomationElementCollection elements;
            try
            {
                Condition filter = new OrCondition(
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Button),
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.MenuItem),
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.TabItem),
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.CheckBox),
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.RadioButton),
                    new PropertyCondition(AutomationElement.ControlTypeProperty, ControlType.Hyperlink));
                AndCondition eligible = new AndCondition(
                    filter,
                    new PropertyCondition(AutomationElement.IsOffscreenProperty, false),
                    new PropertyCondition(AutomationElement.IsPasswordProperty, false));

                CacheRequest cache = new CacheRequest();
                cache.TreeScope = TreeScope.Element;
                cache.AutomationElementMode = AutomationElementMode.Full;
                cache.Add(AutomationElement.ControlTypeProperty);
                cache.Add(AutomationElement.BoundingRectangleProperty);
                cache.Add(AutomationElement.NameProperty);
                cache.Add(AutomationElement.IsEnabledProperty);
                using (cache.Activate())
                {
                    elements = root.FindAll(TreeScope.Descendants, eligible);
                }
            }
            catch (Exception)
            {
                return WatchObservation.Of(WatchState.Unsupported);
            }

            if (!IsBoundWindowValid(rootHandle, expectedProcessId))
            {
                return WatchObservation.Of(WatchState.Unsupported);
            }
            if (elements == null)
            {
                return WatchObservation.Of(WatchState.Missing);
            }

            int exactCount = 0;
            int substringCount = 0;
            Candidate exactFirst = null;
            Candidate substringFirst = null;
            int count = elements.Count;
            for (int i = 0; i < count; i++)
            {
                try
                {
                    Candidate candidate;
                    if (!TryReadCandidate(elements[i], out candidate))
                    {
                        continue;
                    }
                    if (string.Equals(candidate.Name, query, StringComparison.OrdinalIgnoreCase))
                    {
                        if (exactCount == 0)
                        {
                            exactFirst = candidate;
                        }
                        exactCount++;
                    }
                    else if (candidate.Name.IndexOf(query, StringComparison.OrdinalIgnoreCase) >= 0)
                    {
                        if (substringCount == 0)
                        {
                            substringFirst = candidate;
                        }
                        substringCount++;
                    }
                }
                catch (Exception) { }
            }

            Candidate winner = null;
            if (exactCount == 1)
            {
                winner = exactFirst;
            }
            else if (exactCount > 1)
            {
                return WatchObservation.Of(WatchState.Ambiguous);
            }
            else if (substringCount == 1)
            {
                winner = substringFirst;
            }
            else if (substringCount > 1)
            {
                return WatchObservation.Of(WatchState.Ambiguous);
            }
            else
            {
                return WatchObservation.Of(WatchState.Missing);
            }

            // Do not draw an actionable outline over a different application.
            if (!FindController.CoversCenter(rootHandle, winner.Bounds))
                return WatchObservation.Of(WatchState.Missing);
            WatchObservation match = BuildFound(winner, windowBounds, keepElement);
            // A unique partial name is useful for finding a control, but is not
            // enough evidence to grant a write. The full accessible name is required.
            if (exactCount != 1) match.HasTogglePattern = false;
            return match;
        }

        private static WatchObservation BuildFound(Candidate winner, PixelBounds windowBounds, bool keepElement)
        {
            WatchObservation observation = new WatchObservation();
            observation.State = WatchState.Found;
            observation.Kind = winner.Kind;
            observation.Enabled = winner.Enabled;
            observation.Bounds = winner.Bounds;
            observation.WindowBounds = windowBounds;
            observation.Checked = null;

            string identity;
            bool transientIdentityFailure;
            if (TryReadIdentity(winner.Element, out identity, out transientIdentityFailure))
            {
                observation.Identity = identity;
            }
            else
            {
                observation.Identity = null;
                if (transientIdentityFailure)
                {
                    return WatchObservation.Of(WatchState.Unsupported);
                }
            }

            if (winner.Kind == UiControlKind.CheckBox)
            {
                object patternObject;
                bool hasPattern = false;
                try
                {
                    hasPattern = winner.Element.TryGetCurrentPattern(TogglePattern.Pattern, out patternObject);
                }
                catch (ElementNotAvailableException)
                {
                    return WatchObservation.Of(WatchState.Unsupported);
                }
                catch (COMException)
                {
                    return WatchObservation.Of(WatchState.Unsupported);
                }
                catch (Exception)
                {
                    hasPattern = false;
                    patternObject = null;
                }

                TogglePattern toggle = patternObject as TogglePattern;
                if (hasPattern && toggle != null)
                {
                    observation.HasTogglePattern = true;
                    try
                    {
                        observation.RawToggleState = toggle.Current.ToggleState;
                        observation.HasRawToggleState = true;
                        observation.Checked = MapToggleState(observation.RawToggleState);
                    }
                    catch (ElementNotAvailableException)
                    {
                        return WatchObservation.Of(WatchState.Unsupported);
                    }
                    catch (COMException)
                    {
                        return WatchObservation.Of(WatchState.Unsupported);
                    }
                    catch (Exception)
                    {
                        observation.HasRawToggleState = false;
                        observation.Checked = null;
                    }
                }
            }

            if (keepElement)
            {
                observation.Element = winner.Element;
            }
            return observation;
        }

        private static bool TryReadCandidate(AutomationElement element, out Candidate candidate)
        {
            candidate = null;
            if (element == null)
            {
                return false;
            }
            try
            {
                AutomationElement.AutomationElementInformation info = element.Cached;
                UiControlKind kind;
                if (!UiaControlFinder.TryMapKind(info.ControlType, out kind))
                {
                    return false;
                }
                PixelBounds bounds;
                if (!UiaControlFinder.TryConvertBounds(info.BoundingRectangle, out bounds))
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

                candidate = new Candidate();
                candidate.Element = element;
                candidate.Kind = kind;
                candidate.Name = name;
                candidate.Bounds = bounds;
                candidate.Enabled = info.IsEnabled;
                return true;
            }
            catch (Exception)
            {
                return false;
            }
        }

        internal static bool TryReadIdentity(AutomationElement element, out string identity, out bool transientFailure)
        {
            identity = null;
            transientFailure = false;
            if (element == null)
            {
                return false;
            }
            try
            {
                int[] ids = element.GetRuntimeId();
                if (ids == null || ids.Length == 0)
                {
                    return false;
                }
                StringBuilder builder = new StringBuilder();
                for (int i = 0; i < ids.Length; i++)
                {
                    if (i > 0)
                    {
                        builder.Append('.');
                    }
                    builder.Append(ids[i].ToString(CultureInfo.InvariantCulture));
                }
                identity = builder.ToString();
                return identity.Length > 0;
            }
            catch (ElementNotAvailableException)
            {
                transientFailure = true;
                return false;
            }
            catch (COMException)
            {
                transientFailure = true;
                return false;
            }
            catch (Exception)
            {
                return false;
            }
        }

        internal static bool? MapToggleState(ToggleState state)
        {
            if (state == ToggleState.On)
            {
                return true;
            }
            if (state == ToggleState.Off)
            {
                return false;
            }
            return null;
        }
    }

    internal enum WatchToggleOutcome
    {
        Applied,
        Stale,
        Unknown,
        Error
    }

    internal sealed class WatchToggleResult
    {
        public WatchToggleOutcome Outcome;
        public bool? Checked;
        public bool ToggleInvoked;

        public static WatchToggleResult Applied(bool? checkedValue)
        {
            WatchToggleResult result = new WatchToggleResult();
            result.Outcome = WatchToggleOutcome.Applied;
            result.Checked = checkedValue;
            result.ToggleInvoked = true;
            return result;
        }

        public static WatchToggleResult Stale(bool invoked)
        {
            WatchToggleResult result = new WatchToggleResult();
            result.Outcome = WatchToggleOutcome.Stale;
            result.ToggleInvoked = invoked;
            return result;
        }

        public static WatchToggleResult Unknown(bool invoked)
        {
            WatchToggleResult result = new WatchToggleResult();
            result.Outcome = WatchToggleOutcome.Unknown;
            result.ToggleInvoked = invoked;
            return result;
        }

        public static WatchToggleResult Error(bool invoked)
        {
            WatchToggleResult result = new WatchToggleResult();
            result.Outcome = WatchToggleOutcome.Error;
            result.ToggleInvoked = invoked;
            return result;
        }
    }

    internal static class UiaWatchToggle
    {
        public static WatchToggleResult Execute(
            IntPtr rootHandle,
            uint expectedProcessId,
            string query,
            WatchView expected,
            long requestedRevision,
            WatchToggleInvocation invocation)
        {
            if (expected == null ||
                !WatchTogglePolicy.CanRequestToggle(expected, expected.Rev, requestedRevision))
            {
                return WatchToggleResult.Stale(false);
            }
            if (!UiaWatchObserver.IsBoundWindowValid(rootHandle, expectedProcessId) ||
                IsCancelled(invocation))
            {
                return WatchToggleResult.Stale(false);
            }

            WatchObservation fresh;
            try
            {
                fresh = UiaWatchObserver.Observe(rootHandle, expectedProcessId, query, true);
            }
            catch (Exception)
            {
                return WatchToggleResult.Error(false);
            }

            if (IsCancelled(invocation))
            {
                return WatchToggleResult.Stale(false);
            }
            if (fresh.State == WatchState.Error)
            {
                return WatchToggleResult.Error(false);
            }
            if (fresh.State != WatchState.Found ||
                fresh.Element == null ||
                fresh.Kind != UiControlKind.CheckBox ||
                !fresh.Enabled ||
                !fresh.HasTogglePattern ||
                !fresh.HasRawToggleState ||
                string.IsNullOrEmpty(fresh.Identity))
            {
                return WatchToggleResult.Stale(false);
            }
            if (!UiaWatchObserver.IsBoundWindowValid(rootHandle, expectedProcessId) ||
                !WatchUtil.SameBounds(fresh.Bounds, expected.Bounds) ||
                !WatchUtil.SameBounds(fresh.WindowBounds, expected.WindowBounds) ||
                fresh.RawToggleState != expected.RawToggleState ||
                !WatchUtil.SameNullableBool(fresh.Checked, expected.Checked) ||
                !string.Equals(fresh.Identity, expected.Identity, StringComparison.Ordinal))
            {
                return WatchToggleResult.Stale(false);
            }

            object patternObject;
            try
            {
                if (!fresh.Element.TryGetCurrentPattern(TogglePattern.Pattern, out patternObject))
                {
                    return WatchToggleResult.Stale(false);
                }
            }
            catch (ElementNotAvailableException)
            {
                return WatchToggleResult.Stale(false);
            }
            catch (COMException)
            {
                return WatchToggleResult.Stale(false);
            }
            TogglePattern toggle = patternObject as TogglePattern;
            if (toggle == null)
            {
                return WatchToggleResult.Stale(false);
            }

            if (IsCancelled(invocation) ||
                !UiaWatchObserver.IsBoundWindowValid(rootHandle, expectedProcessId))
            {
                return WatchToggleResult.Stale(false);
            }

            try
            {
                string currentIdentity;
                bool transientIdentityFailure;
                if (!UiaWatchObserver.TryReadIdentity(fresh.Element, out currentIdentity, out transientIdentityFailure) ||
                    !string.Equals(currentIdentity, expected.Identity, StringComparison.Ordinal))
                {
                    return WatchToggleResult.Stale(false);
                }
                if (!string.Equals((fresh.Element.Current.Name ?? "").Trim(), query, StringComparison.OrdinalIgnoreCase) ||
                    !fresh.Element.Current.IsEnabled || fresh.Element.Current.IsPassword ||
                    fresh.Element.Current.IsOffscreen ||
                    fresh.Element.Current.ControlType != ControlType.CheckBox)
                {
                    return WatchToggleResult.Stale(false);
                }
                PixelBounds currentBounds;
                if (!UiaControlFinder.TryConvertBounds(fresh.Element.Current.BoundingRectangle, out currentBounds) ||
                    !WatchUtil.SameBounds(currentBounds, expected.Bounds))
                {
                    return WatchToggleResult.Stale(false);
                }
                if (toggle.Current.ToggleState != expected.RawToggleState)
                {
                    return WatchToggleResult.Stale(false);
                }
            }
            catch (ElementNotAvailableException)
            {
                return WatchToggleResult.Stale(false);
            }
            catch (COMException)
            {
                return WatchToggleResult.Stale(false);
            }
            catch (InvalidOperationException)
            {
                return WatchToggleResult.Stale(false);
            }
            catch (NotSupportedException)
            {
                return WatchToggleResult.Stale(false);
            }
            catch (Exception)
            {
                return WatchToggleResult.Error(false);
            }

            if (IsCancelled(invocation) ||
                !UiaWatchObserver.IsBoundWindowValid(rootHandle, expectedProcessId) ||
                !FindController.CoversCenter(rootHandle, expected.Bounds))
            {
                return WatchToggleResult.Stale(false);
            }
            if (invocation != null)
            {
                invocation.Invoked = true;
            }
            try
            {
                toggle.Toggle();
            }
            catch (Exception)
            {
                return WatchToggleResult.Unknown(true);
            }

            bool readbackOk = false;
            bool? readbackChecked = null;
            for (int attempt = 0; attempt < 4; attempt++)
            {
                try
                {
                    Thread.Sleep(25);
                    ToggleState state = toggle.Current.ToggleState;
                    readbackChecked = UiaWatchObserver.MapToggleState(state);
                    readbackOk = true;
                    if (state != expected.RawToggleState)
                    {
                        break;
                    }
                }
                catch (Exception)
                {
                    break;
                }
            }

            if (!readbackOk)
            {
                WatchObservation after = UiaWatchObserver.Observe(rootHandle, expectedProcessId, query, false);
                if (after.State == WatchState.Found &&
                    string.Equals(after.Identity, expected.Identity, StringComparison.Ordinal) &&
                    after.HasRawToggleState)
                {
                    readbackChecked = after.Checked;
                    readbackOk = true;
                }
            }

            if (!readbackOk || !readbackChecked.HasValue || readbackChecked == expected.Checked ||
                !UiaWatchObserver.IsBoundWindowValid(rootHandle, expectedProcessId))
            {
                return WatchToggleResult.Unknown(true);
            }
            return WatchToggleResult.Applied(readbackChecked);
        }

        private static bool IsCancelled(WatchToggleInvocation invocation)
        {
            return invocation != null && invocation.Cancelled;
        }
    }

    internal sealed class WatchController
    {
        private const int HoverDelayMs = 3000;
        private const int MaxObservationMs = 60000;
        private const int PollIntervalMs = 125;
        private const int MainLoopMs = 20;

        // A sleeping STA can strand the UIA provider's synchronous window messages.
        // Wait for either input or the next tick and keep the WinForms pump responsive.
        [DllImport("user32.dll")]
        private static extern uint MsgWaitForMultipleObjectsEx(uint count, IntPtr handles,
            uint milliseconds, uint wakeMask, uint flags);

        private static void PumpOnce()
        {
            Application.DoEvents();
            const uint QsAllInput = 0x04FF, MwmoInputAvailable = 0x0004;
            MsgWaitForMultipleObjectsEx(0, IntPtr.Zero, MainLoopMs, QsAllInput, MwmoInputAvailable);
        }
        private const int HeartbeatMs = 1000;
        private const int ToggleTimeoutMs = 3000;
        private const int MaxConsecutiveFailures = 3;

        private readonly WatchProtocol protocol = new WatchProtocol();
        private readonly AutoResetEvent pollStop = new AutoResetEvent(false);
        private readonly object observationGate = new object();
        private readonly WatchTracker tracker = new WatchTracker();
        private WatchObservation latestObservation;
        private bool hasObservation;
        private WatchView currentView;
        private WatchOverlay overlay;
        private Thread pollThread;
        private IntPtr boundRoot;
        private uint boundPid;
        private string query;
        private long revision;
        private string currentLine;
        private readonly Stopwatch sinceOutput = Stopwatch.StartNew();
        // A liveness heartbeat is not a fresh UIA observation. Never let a hung
        // provider leave an active highlight or an actionable ticket on screen.
        private readonly Stopwatch sinceObservation = new Stopwatch();

        public static int Run()
        {
            WatchController controller = new WatchController();
            return controller.Execute();
        }

        private int Execute()
        {
#if SKYRISE_ISOLATED_WINDOW
            WatchSelfTest.WatchSelfTestForm isolated = null;
#endif
            WatchInput input = null;
            try
            {
                EmitLine("{\"state\":\"selecting\",\"rev\":0}");
                input = new WatchInput();
                input.Start();

                string selectedQuery = null;
                while (selectedQuery == null)
                {
                    WatchInputEvent inputEvent;
                    while (input.TryDequeue(out inputEvent))
                    {
                        if (inputEvent.Kind == WatchInputKind.Eof)
                        {
                            return FinishTerminal(WatchState.Ended, 1, 0);
                        }
                        if (inputEvent.Kind == WatchInputKind.Error)
                        {
                            return FinishTerminal(WatchState.Error, 1, 1);
                        }
                        if (inputEvent.Kind == WatchInputKind.Query)
                        {
                            if (inputEvent.HadBom)
                            {
                                return FinishTerminal(WatchState.Error, 1, 1);
                            }
                            string normalized;
                            if (!ControlQuery.TryNormalize(inputEvent.Text, out normalized))
                            {
                                return FinishTerminal(WatchState.Error, 1, 1);
                            }
                            selectedQuery = normalized;
                            break;
                        }
                        return FinishTerminal(WatchState.Error, 1, 1);
                    }
                    if (selectedQuery == null)
                    {
                        HeartbeatIfDue();
                        Thread.Sleep(MainLoopMs);
                    }
                }
                query = selectedQuery;

#if SKYRISE_ISOLATED_WINDOW
                // The test build cannot select a user window. It shares the real
                // stdio protocol, UIA worker, overlay and toggle path with --watch.
                isolated = new WatchSelfTest.WatchSelfTestForm();
                isolated.Build();
                isolated.Show();
                Application.DoEvents();
                boundRoot = isolated.Handle;
                boundPid = NativeMethods.GetCurrentProcessId();
#else
                Stopwatch hover = Stopwatch.StartNew();
                while (hover.ElapsedMilliseconds < HoverDelayMs)
                {
                    WatchInputEvent inputEvent;
                    while (input.TryDequeue(out inputEvent))
                    {
                        int selectionResult;
                        if (HandleSelectionInput(inputEvent, out selectionResult))
                        {
                            return selectionResult;
                        }
                    }
                    HeartbeatIfDue();
                    int remaining = HoverDelayMs - (int)hover.ElapsedMilliseconds;
                    if (remaining > 0)
                    {
                        Thread.Sleep(Math.Min(MainLoopMs, remaining));
                    }
                }

                WatchInputEvent pending;
                while (input.TryDequeue(out pending))
                {
                    int selectionResult;
                    if (HandleSelectionInput(pending, out selectionResult))
                    {
                        return selectionResult;
                    }
                }

                FindController.TargetWindow target;
                NativeMethods.POINT unusedCursor;
                GuideStatus selectionFailure;
                if (!FindController.TryCaptureHoveredWindow(out target, out unusedCursor, out selectionFailure))
                {
                    if (selectionFailure == GuideStatus.Error)
                    {
                        return FinishTerminal(WatchState.Error, 1, 1);
                    }
                    return FinishTerminal(WatchState.Unsupported, 1, 0);
                }

                boundRoot = target.Handle;
                boundPid = target.ProcessId;
#endif
                overlay = new WatchOverlay();
                pollThread = new Thread(PollLoop);
                pollThread.IsBackground = true;
                pollThread.Name = "SkyRiseWatchUIA";
                pollThread.SetApartmentState(ApartmentState.MTA);
                pollThread.Start();

                Stopwatch observationClock = Stopwatch.StartNew();
                sinceObservation.Restart();
                while (true)
                {
                    if (observationClock.ElapsedMilliseconds >= MaxObservationMs ||
                        sinceObservation.ElapsedMilliseconds > (currentView == null ? 5500 : 2500))
                    {
                        return FinishTerminal(currentView == null ? WatchState.Error : WatchState.Ended, revision + 1, 0);
                    }
                    WatchInputEvent inputEvent;
                    while (input.TryDequeue(out inputEvent))
                    {
                        if (inputEvent.Kind == WatchInputKind.Eof)
                        {
                            return FinishTerminal(WatchState.Ended, revision + 1, 0);
                        }
                        if (inputEvent.Kind == WatchInputKind.Error)
                        {
                            return FinishTerminal(WatchState.Error, revision + 1, 1);
                        }
                        if (inputEvent.Kind == WatchInputKind.Command)
                        {
                            string command = inputEvent.Text == null ? null : inputEvent.Text.Trim();
                            if (string.IsNullOrEmpty(command))
                            {
                                continue;
                            }
                            if (WatchCommand.IsStop(command))
                            {
                                return FinishTerminal(WatchState.Ended, revision + 1, 0);
                            }
                            long requestedRevision;
                            if (WatchCommand.TryParseToggle(command, out requestedRevision))
                            {
                                return HandleToggle(requestedRevision);
                            }
                            return FinishTerminal(WatchState.Error, revision + 1, 1);
                        }
                        return FinishTerminal(WatchState.Error, revision + 1, 1);
                    }

                    if (!UiaWatchObserver.IsBoundWindowValid(boundRoot, boundPid))
                    {
                        return FinishTerminal(WatchState.Unsupported, revision + 1, 0);
                    }

                    WatchObservation observation;
                    if (TryTakeObservation(out observation))
                    {
                        if (observation.State == WatchState.Unsupported)
                        {
                            return FinishTerminal(WatchState.Unsupported, revision + 1, 0);
                        }
                        if (observation.State == WatchState.Error)
                        {
                            return FinishTerminal(WatchState.Error, revision + 1, 1);
                        }
                        sinceObservation.Restart();
                        ApplyObservation(observation);
                    }

                    HeartbeatIfDue();
                    PumpOnce();
                }
            }
            catch (Exception)
            {
                long errorRevision = revision > 0 ? revision + 1 : 1;
                return FinishTerminal(WatchState.Error, errorRevision, 1);
            }
            finally
            {
                StopPolling(60);
                CleanupOverlay();
                protocol.Close();
#if SKYRISE_ISOLATED_WINDOW
                if (isolated != null) isolated.Dispose();
#endif
            }
        }

        private bool HandleSelectionInput(WatchInputEvent inputEvent, out int result)
        {
            result = 0;
            if (inputEvent.Kind == WatchInputKind.Eof)
            {
                result = FinishTerminal(WatchState.Ended, 1, 0);
                return true;
            }
            if (inputEvent.Kind == WatchInputKind.Error)
            {
                result = FinishTerminal(WatchState.Error, 1, 1);
                return true;
            }
            if (inputEvent.Kind == WatchInputKind.Command)
            {
                string command = inputEvent.Text == null ? null : inputEvent.Text.Trim();
                if (string.IsNullOrEmpty(command))
                {
                    return false;
                }
                if (WatchCommand.IsStop(command))
                {
                    result = FinishTerminal(WatchState.Ended, 1, 0);
                    return true;
                }
                long ignored;
                if (WatchCommand.TryParseToggle(command, out ignored))
                {
                    result = FinishTerminal(WatchState.Stale, 1, 0);
                    return true;
                }
                result = FinishTerminal(WatchState.Error, 1, 1);
                return true;
            }
            result = FinishTerminal(WatchState.Error, 1, 1);
            return true;
        }

        private void PollLoop()
        {
            int failures = 0;
            Stopwatch cycle = Stopwatch.StartNew();
            while (!pollStop.WaitOne(0))
            {
                WatchObservation observation;
                try
                {
                    observation = UiaWatchObserver.Observe(boundRoot, boundPid, query, false);
                }
                catch (Exception)
                {
                    observation = WatchObservation.Of(WatchState.Error);
                }
                if (pollStop.WaitOne(0))
                {
                    return;
                }

                if (observation.State == WatchState.Unsupported || observation.State == WatchState.Error)
                {
                    if (!UiaWatchObserver.IsBoundWindowValid(boundRoot, boundPid))
                    {
                        PublishObservation(WatchObservation.Of(WatchState.Unsupported));
                        return;
                    }
                    failures++;
                    if (failures >= MaxConsecutiveFailures)
                    {
                        PublishObservation(observation);
                        return;
                    }
                }
                else
                {
                    failures = 0;
                    PublishObservation(observation);
                }

                int remaining = PollIntervalMs - (int)cycle.ElapsedMilliseconds;
                if (remaining < 1)
                {
                    remaining = 1;
                }
                if (pollStop.WaitOne(remaining))
                {
                    return;
                }
                cycle.Restart();
            }
        }

        private void PublishObservation(WatchObservation observation)
        {
            lock (observationGate)
            {
                latestObservation = observation;
                hasObservation = true;
            }
        }

        private bool TryTakeObservation(out WatchObservation observation)
        {
            lock (observationGate)
            {
                if (!hasObservation)
                {
                    observation = null;
                    return false;
                }
                observation = latestObservation;
                latestObservation = null;
                hasObservation = false;
                return true;
            }
        }

        private void ApplyObservation(WatchObservation observation)
        {
            long nextRevision = revision + 1;
            WatchView nextView = tracker.Update(observation, nextRevision);
            if (currentView != null && currentView.SameObservation(nextView))
            {
                return;
            }

            revision = nextRevision;
            currentView = nextView;
            if (nextView.State == WatchState.Found)
            {
                if (overlay != null)
                {
                    try
                    {
                        if (!overlay.UpdateHighlight(nextView.Bounds, DisplayMetrics.Read(boundRoot)))
                        {
                            overlay.HideOverlay();
                        }
                    }
                    catch (Exception)
                    {
                        overlay.HideOverlay();
                    }
                }
                if (overlay == null || !overlay.IsOverlayVisible)
                {
                    throw new InvalidOperationException("Unable to display the tracking outline.");
                }
                EmitLine(WatchProtocol.FormatFound(
                    "found",
                    revision,
                    nextView.Kind,
                    nextView.Checked,
                    nextView.CanToggle));
            }
            else if (nextView.State == WatchState.Missing || nextView.State == WatchState.Ambiguous)
            {
                if (overlay != null)
                {
                    overlay.HideOverlay();
                }
                EmitLine(WatchProtocol.FormatState(nextView.State, revision));
            }
        }

        private int HandleToggle(long requestedRevision)
        {
            if (!WatchTogglePolicy.CanRequestToggle(currentView, revision, requestedRevision))
            {
                return FinishTerminal(WatchState.Stale, revision + 1, 0);
            }

            if (!StopPolling(1200))
            {
                return FinishTerminal(WatchState.Stale, revision + 1, 0);
            }

            // A new sample can arrive between the last UI refresh and the command.
            WatchObservation last;
            if (TryTakeObservation(out last) && !currentView.SameObservation(tracker.Update(last, revision)))
            {
                return FinishTerminal(WatchState.Stale, revision + 1, 0);
            }
            if (sinceObservation.ElapsedMilliseconds > 2500 || overlay == null || !overlay.IsOverlayVisible)
            {
                return FinishTerminal(WatchState.Stale, revision + 1, 0);
            }
            WatchView expected = currentView.Clone();
            WatchToggleInvocation invocation = new WatchToggleInvocation();
            WatchToggleResult toggleResult = null;
            ManualResetEvent completed = new ManualResetEvent(false);
            Thread worker = new Thread(delegate()
            {
                try
                {
                    toggleResult = UiaWatchToggle.Execute(
                        boundRoot,
                        boundPid,
                        query,
                        expected,
                        requestedRevision,
                        invocation);
                }
                catch (Exception)
                {
                    toggleResult = WatchToggleResult.Error(false);
                }
                finally
                {
                    completed.Set();
                }
            });
            worker.IsBackground = true;
            worker.Name = "SkyRiseWatchToggle";
            worker.SetApartmentState(ApartmentState.MTA);
            worker.Start();

            Stopwatch wait = Stopwatch.StartNew();
            while (!completed.WaitOne(0))
            {
                PumpOnce();
                if (wait.ElapsedMilliseconds >= ToggleTimeoutMs)
                {
                    break;
                }
            }

            if (!completed.WaitOne(0) || toggleResult == null)
            {
                invocation.Cancelled = true;
                return FinishTerminal(WatchState.Unknown, revision + 1, 0);
            }

            if (toggleResult.Outcome == WatchToggleOutcome.Applied)
            {
                return FinishApplied(revision + 1, toggleResult.Checked);
            }
            if (toggleResult.Outcome == WatchToggleOutcome.Unknown)
            {
                return FinishTerminal(WatchState.Unknown, revision + 1, 0);
            }
            if (toggleResult.Outcome == WatchToggleOutcome.Error)
            {
                return FinishTerminal(WatchState.Error, revision + 1, 1);
            }
            return FinishTerminal(WatchState.Stale, revision + 1, 0);
        }

        private bool StopPolling(int joinMs)
        {
            try
            {
                pollStop.Set();
            }
            catch (ObjectDisposedException) { }

            Thread thread = pollThread;
            if (thread == null || !thread.IsAlive)
            {
                return true;
            }
            Stopwatch wait = Stopwatch.StartNew();
            while (thread.IsAlive && wait.ElapsedMilliseconds < joinMs)
            {
                if (thread.Join(15))
                {
                    return true;
                }
                try
                {
                    Application.DoEvents();
                }
                catch (Exception) { }
            }
            return !thread.IsAlive;
        }

        private void CleanupOverlay()
        {
            WatchOverlay current = overlay;
            overlay = null;
            if (current != null)
            {
                try
                {
                    current.DestroyOverlay();
                }
                catch (Exception) { }
            }
        }

        private int FinishTerminal(WatchState state, long terminalRevision, int exitCode)
        {
            CleanupOverlay();
            StopPolling(60);
            revision = terminalRevision > 0 ? terminalRevision : 1;
            EmitLine(WatchProtocol.FormatState(state, revision));
            return exitCode;
        }

        private int FinishApplied(long appliedRevision, bool? checkedValue)
        {
            CleanupOverlay();
            StopPolling(60);
            revision = appliedRevision;
            EmitLine(WatchProtocol.FormatFound(
                "applied",
                revision,
                UiControlKind.CheckBox,
                checkedValue,
                false));
            return 0;
        }

        private void EmitLine(string line)
        {
            currentLine = line;
            protocol.WriteLine(line);
            sinceOutput.Restart();
        }

        private void HeartbeatIfDue()
        {
            if (currentLine != null && sinceOutput.ElapsedMilliseconds >= HeartbeatMs)
            {
                protocol.WriteLine(currentLine);
                sinceOutput.Restart();
            }
        }
    }

    internal static class WatchSelfTest
    {
        private const int MtaTimeoutMs = 2500;
        private const int OverallTimeoutMs = 15000;
        private static volatile bool finished;

        public static bool Run()
        {
            finished = false;
            Thread watchdog = new Thread(Watchdog);
            watchdog.IsBackground = true;
            watchdog.Name = "SkyRiseWatchSelfTestWatchdog";
            watchdog.Start();

            WatchSelfTestForm form = null;
            WatchOverlay overlay = null;
            try
            {
                if (!RunCommandChecks())
                {
                    return false;
                }

                form = new WatchSelfTestForm();
                form.Build();
                form.Show();
                Application.DoEvents();
                Thread.Sleep(60);
                Application.DoEvents();

                IntPtr hwnd = form.Handle;
                uint processId = NativeMethods.GetCurrentProcessId();
                string query = "GuideWatchSelfTestCheck";
                if (!UiaWatchObserver.IsBoundWindowValid(hwnd, processId))
                {
                    return false;
                }
                if ((WatchNative.GetWindowLong(hwnd, WatchNative.GWL_EXSTYLE) & NativeMethods.WS_EX_NOACTIVATE) == 0)
                {
                    return false;
                }

                WatchObservation first = null;
                for (int attempt = 0; attempt < 10; attempt++)
                {
                    if (!ObserveOnMta(hwnd, processId, query, true, out first))
                    {
                        return false;
                    }
                    if (first.State == WatchState.Found)
                    {
                        break;
                    }
                    Application.DoEvents();
                    Thread.Sleep(50);
                }
                if (first == null || first.State != WatchState.Found ||
                    first.Kind != UiControlKind.CheckBox ||
                    first.Checked != false ||
                    !first.Enabled ||
                    !first.HasTogglePattern ||
                    !first.HasRawToggleState ||
                    first.RawToggleState != ToggleState.Off ||
                    string.IsNullOrEmpty(first.Identity))
                {
                    return false;
                }
                WatchObservation partial;
                if (!ObserveOnMta(hwnd, processId, "WatchSelfTestCheck", false, out partial) ||
                    partial.State != WatchState.Found || partial.HasTogglePattern) return false;
                Rectangle firstExpected = form.CheckScreenBounds();
                if (!BoundsClose(first.Bounds, firstExpected, 4))
                {
                    return false;
                }

                WatchTracker tracker = new WatchTracker();
                long revision = 1;
                if (tracker.Update(first, revision).CanToggle) return false;
                WatchObservation stable;
                if (!ObserveOnMta(hwnd, processId, query, false, out stable)) return false;
                WatchView view = tracker.Update(stable, ++revision);
                if (view.State != WatchState.Found ||
                    view.Kind != UiControlKind.CheckBox ||
                    view.Checked != false ||
                    !view.CanToggle ||
                    !view.IdentityStable)
                {
                    return false;
                }

                overlay = new WatchOverlay();
                if (!overlay.UpdateHighlight(view.Bounds, DisplayMetrics.Read(hwnd)))
                {
                    return false;
                }
                if (!overlay.IsOverlayVisible)
                {
                    return false;
                }
                IntPtr overlayHandle = overlay.Handle;
                int requiredExStyle = NativeMethods.WS_EX_LAYERED |
                    NativeMethods.WS_EX_TRANSPARENT |
                    NativeMethods.WS_EX_NOACTIVATE;
                if ((WatchNative.GetWindowLong(overlayHandle, WatchNative.GWL_EXSTYLE) & requiredExStyle) != requiredExStyle)
                {
                    return false;
                }
                if (!OverlayRectMatches(overlayHandle, overlay.LastOverlayBounds))
                {
                    return false;
                }

                form.Check.Location = new Point(70, 80);
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();
                WatchObservation moved;
                if (!ObserveOnMta(hwnd, processId, query, false, out moved) ||
                    moved.State != WatchState.Found ||
                    !BoundsClose(moved.Bounds, form.CheckScreenBounds(), 4) ||
                    WatchUtil.SameBounds(moved.Bounds, first.Bounds))
                {
                    return false;
                }
                revision++;
                WatchView movedView = tracker.Update(moved, revision);
                if (!movedView.CanToggle ||
                    !overlay.UpdateHighlight(movedView.Bounds, DisplayMetrics.Read(hwnd)) ||
                    !OverlayRectMatches(overlayHandle, overlay.LastOverlayBounds))
                {
                    return false;
                }

                form.Location = new Point(120, 100);
                Application.DoEvents();
                Thread.Sleep(50);
                Application.DoEvents();
                WatchObservation formMoved;
                if (!ObserveOnMta(hwnd, processId, query, false, out formMoved) ||
                    formMoved.State != WatchState.Found ||
                    !BoundsClose(formMoved.Bounds, form.CheckScreenBounds(), 4))
                {
                    return false;
                }
                revision++;
                WatchView formMovedView = tracker.Update(formMoved, revision);
                if (!formMovedView.CanToggle ||
                    !overlay.UpdateHighlight(formMovedView.Bounds, DisplayMetrics.Read(hwnd)) ||
                    !OverlayRectMatches(overlayHandle, overlay.LastOverlayBounds))
                {
                    return false;
                }

                form.Check.Visible = false;
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();
                WatchObservation gone;
                if (!ObserveOnMta(hwnd, processId, query, false, out gone) ||
                    gone.State != WatchState.Missing)
                {
                    return false;
                }
                overlay.HideOverlay();
                if (overlay.IsOverlayVisible || NativeMethods.IsWindowVisible(overlayHandle))
                {
                    return false;
                }

                form.Check.Visible = true;
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();
                WatchObservation restored;
                if (!ObserveOnMta(hwnd, processId, query, false, out restored) ||
                    restored.State != WatchState.Found ||
                    string.IsNullOrEmpty(restored.Identity) ||
                    !string.Equals(restored.Identity, first.Identity, StringComparison.Ordinal))
                {
                    return false;
                }
                revision++;
                WatchView restoredView = tracker.Update(restored, revision);
                if (!restoredView.CanToggle ||
                    !overlay.UpdateHighlight(restoredView.Bounds, DisplayMetrics.Read(hwnd)))
                {
                    return false;
                }

                form.SetDuplicateVisible(true);
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();
                WatchObservation duplicate;
                if (!ObserveOnMta(hwnd, processId, query, false, out duplicate) ||
                    duplicate.State != WatchState.Ambiguous)
                {
                    return false;
                }
                overlay.HideOverlay();
                if (overlay.IsOverlayVisible)
                {
                    return false;
                }
                form.SetDuplicateVisible(false);
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();

                form.Check.Enabled = false;
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();
                WatchObservation disabled;
                if (!ObserveOnMta(hwnd, processId, query, false, out disabled) ||
                    disabled.State != WatchState.Found)
                {
                    return false;
                }
                revision++;
                WatchView disabledView = tracker.Update(disabled, revision);
                if (disabledView.CanToggle || disabledView.Checked != false)
                {
                    return false;
                }

                form.Check.Enabled = true;
                Application.DoEvents();
                Thread.Sleep(40);
                Application.DoEvents();
                WatchObservation ready;
                if (!ObserveOnMta(hwnd, processId, query, false, out ready) ||
                    ready.State != WatchState.Found ||
                    ready.Checked != false ||
                    !ready.Enabled ||
                    !ready.HasTogglePattern ||
                    !ready.HasRawToggleState)
                {
                    return false;
                }
                revision++;
                WatchView readyView = tracker.Update(ready, revision);
                if (!readyView.CanToggle || readyView.State != WatchState.Found)
                {
                    return false;
                }
                if (!overlay.UpdateHighlight(readyView.Bounds, DisplayMetrics.Read(hwnd)))
                {
                    return false;
                }

                WatchObservation buttonObservation;
                if (!ObserveOnMta(hwnd, processId, "GuideWatchSelfTestButton", false, out buttonObservation) ||
                    buttonObservation.State != WatchState.Found ||
                    buttonObservation.Kind != UiControlKind.Button ||
                    buttonObservation.Checked != null ||
                    buttonObservation.HasTogglePattern)
                {
                    return false;
                }
                WatchTracker buttonTracker = new WatchTracker();
                WatchView buttonView = buttonTracker.Update(buttonObservation, 1);
                if (buttonView.Kind != UiControlKind.Button ||
                    buttonView.Checked != null ||
                    buttonView.CanToggle)
                {
                    return false;
                }

                long oldRevision = readyView.Rev - 1;
                WatchToggleInvocation oldInvocation = new WatchToggleInvocation();
                WatchToggleResult oldResult;
                if (!ToggleOnMta(hwnd, processId, query, readyView, oldRevision, oldInvocation, out oldResult) ||
                    oldResult.Outcome != WatchToggleOutcome.Stale ||
                    oldResult.ToggleInvoked ||
                    oldInvocation.Invoked ||
                    form.CheckedChangeCount != 0 ||
                    form.Check.Checked)
                {
                    return false;
                }

                // The same revision cannot authorize a relocated checkbox.
                Point oldLocation = form.Check.Location;
                form.Check.Location = new Point(oldLocation.X + 15, oldLocation.Y);
                Application.DoEvents();
                WatchToggleInvocation movedInvocation = new WatchToggleInvocation();
                WatchToggleResult movedResult;
                if (!ToggleOnMta(hwnd, processId, query, readyView, readyView.Rev, movedInvocation, out movedResult) ||
                    movedInvocation.Invoked || movedResult.Outcome != WatchToggleOutcome.Stale ||
                    form.CheckedChangeCount != 0) return false;
                form.Check.Location = oldLocation;
                Application.DoEvents();
                WatchToggleInvocation validInvocation = new WatchToggleInvocation();
                WatchToggleResult appliedResult;
                if (!ToggleOnMta(hwnd, processId, query, readyView, readyView.Rev, validInvocation, out appliedResult) ||
                    appliedResult.Outcome != WatchToggleOutcome.Applied ||
                    !appliedResult.ToggleInvoked ||
                    !validInvocation.Invoked ||
                    appliedResult.Checked != true ||
                    !form.Check.Checked ||
                    form.CheckedChangeCount != 1)
                {
                    return false;
                }

                WatchObservation after;
                if (!ObserveOnMta(hwnd, processId, query, false, out after) ||
                    after.State != WatchState.Found ||
                    after.RawToggleState != ToggleState.On ||
                    after.Checked != true)
                {
                    return false;
                }

                IntPtr destroyHandle = overlay.Handle;
                overlay.DestroyOverlay();
                Application.DoEvents();
                if (overlay.IsOverlayVisible ||
                    NativeMethods.IsWindow(destroyHandle) ||
                    NativeMethods.IsWindowVisible(destroyHandle))
                {
                    return false;
                }
                overlay = null;
                return true;
            }
            catch (Exception)
            {
                return false;
            }
            finally
            {
                if (overlay != null)
                {
                    try
                    {
                        overlay.DestroyOverlay();
                    }
                    catch (Exception) { }
                }
                if (form != null)
                {
                    try
                    {
                        form.Hide();
                    }
                    catch (Exception) { }
                    try
                    {
                        form.Dispose();
                    }
                    catch (Exception) { }
                }
                try
                {
                    Application.DoEvents();
                }
                catch (Exception) { }
                finished = true;
            }
        }

        private static bool RunCommandChecks()
        {
            long revision;
            if (!WatchCommand.TryParseToggle("toggle 1", out revision) || revision != 1)
            {
                return false;
            }
            if (!WatchCommand.TryParseToggle("toggle 0", out revision) || revision != 0)
            {
                return false;
            }
            if (WatchCommand.TryParseToggle("toggle", out revision) ||
                WatchCommand.TryParseToggle("toggle -1", out revision) ||
                WatchCommand.TryParseToggle("toggle 1 2", out revision))
            {
                return false;
            }
            if (!WatchCommand.IsStop("stop") || WatchCommand.IsStop("stop now"))
            {
                return false;
            }
            if (WatchProtocol.FormatFound("found", 1, UiControlKind.CheckBox, true, true) !=
                "{\"state\":\"found\",\"rev\":1,\"kind\":\"checkbox\",\"checked\":true,\"canToggle\":true}")
            {
                return false;
            }
            if (WatchProtocol.FormatFound("found", 2, UiControlKind.Button, null, false) !=
                "{\"state\":\"found\",\"rev\":2,\"kind\":\"button\",\"checked\":null,\"canToggle\":false}")
            {
                return false;
            }
            if (WatchProtocol.FormatState(WatchState.Missing, 3) !=
                "{\"state\":\"missing\",\"rev\":3}")
            {
                return false;
            }

            WatchObservation sample = WatchObservation.Of(WatchState.Found);
            sample.Kind = UiControlKind.CheckBox;
            sample.Enabled = true;
            sample.HasTogglePattern = true;
            sample.HasRawToggleState = true;
            sample.RawToggleState = ToggleState.Off;
            sample.Checked = false;
            sample.Bounds = new PixelBounds(10, 20, 30, 40);
            sample.WindowBounds = new PixelBounds(0, 0, 200, 200);
            sample.Identity = "1.2";
            WatchTracker tracker = new WatchTracker();
            if (tracker.Update(sample, 0).CanToggle) return false;
            WatchView firstView = tracker.Update(sample, 1);
            if (!firstView.CanToggle ||
                !WatchTogglePolicy.CanRequestToggle(firstView, 1, 1) ||
                WatchTogglePolicy.CanRequestToggle(firstView, 1, 0))
            {
                return false;
            }
            sample.Identity = "1.3";
            WatchView changedView = tracker.Update(sample, 2);
            if (changedView.CanToggle || changedView.IdentityStable)
            {
                return false;
            }
            WatchView settledView = tracker.Update(sample, 3);
            if (!settledView.CanToggle) return false;
            sample.RawToggleState = ToggleState.Indeterminate;
            sample.Checked = null;
            if (tracker.Update(sample, 4).CanToggle) return false;
            tracker.Update(WatchObservation.Of(WatchState.Missing), 5);
            sample.RawToggleState = ToggleState.Off;
            sample.Checked = false;
            return !tracker.Update(sample, 6).CanToggle && tracker.Update(sample, 7).CanToggle;
        }

        private static bool ObserveOnMta(
            IntPtr hwnd,
            uint processId,
            string query,
            bool keepElement,
            out WatchObservation observation)
        {
            WatchObservation value = null;
            bool ok = RunOnMta<WatchObservation>(
                delegate()
                {
                    return UiaWatchObserver.Observe(hwnd, processId, query, keepElement);
                },
                out value);
            observation = value;
            return ok;
        }

        private static bool ToggleOnMta(
            IntPtr hwnd,
            uint processId,
            string query,
            WatchView expected,
            long requestedRevision,
            WatchToggleInvocation invocation,
            out WatchToggleResult result)
        {
            WatchToggleResult value = null;
            bool ok = RunOnMta<WatchToggleResult>(
                delegate()
                {
                    return UiaWatchToggle.Execute(
                        hwnd,
                        processId,
                        query,
                        expected,
                        requestedRevision,
                        invocation);
                },
                out value);
            result = value;
            return ok;
        }

        private static bool RunOnMta<T>(Func<T> action, out T value)
        {
            value = default(T);
            T captured = default(T);
            Exception failure = null;
            ManualResetEvent completed = new ManualResetEvent(false);
            Thread thread = new Thread(delegate()
            {
                try
                {
                    captured = action();
                }
                catch (Exception ex)
                {
                    failure = ex;
                }
                finally
                {
                    completed.Set();
                }
            });
            thread.IsBackground = true;
            thread.SetApartmentState(ApartmentState.MTA);
            thread.Start();

            Stopwatch wait = Stopwatch.StartNew();
            while (!completed.WaitOne(10))
            {
                try
                {
                    Application.DoEvents();
                }
                catch (Exception) { }
                if (wait.ElapsedMilliseconds >= MtaTimeoutMs)
                {
                    return false;
                }
            }
            if (failure != null)
            {
                return false;
            }
            value = captured;
            return true;
        }

        private static bool BoundsClose(PixelBounds actual, Rectangle expected, int tolerance)
        {
            return Math.Abs(actual.X - expected.X) <= tolerance &&
                Math.Abs(actual.Y - expected.Y) <= tolerance &&
                Math.Abs(actual.Width - expected.Width) <= tolerance &&
                Math.Abs(actual.Height - expected.Height) <= tolerance;
        }

        private static bool OverlayRectMatches(IntPtr hwnd, PixelBounds expected)
        {
            NativeMethods.RECT rect;
            if (!NativeMethods.GetWindowRect(hwnd, out rect))
            {
                return false;
            }
            return Math.Abs(rect.Left - expected.X) <= 1 &&
                Math.Abs(rect.Top - expected.Y) <= 1 &&
                Math.Abs((rect.Right - rect.Left) - expected.Width) <= 1 &&
                Math.Abs((rect.Bottom - rect.Top) - expected.Height) <= 1;
        }

        private static void Watchdog()
        {
            Stopwatch wait = Stopwatch.StartNew();
            while (!finished && wait.ElapsedMilliseconds < OverallTimeoutMs)
            {
                Thread.Sleep(100);
            }
            if (!finished)
            {
                Environment.Exit(1);
            }
        }

        internal sealed class WatchSelfTestForm : Form
        {
            public CheckBox Check;
            public CheckBox Duplicate;
            public Button Button;
            public int CheckedChangeCount;

            public WatchSelfTestForm()
            {
                AutoScaleMode = AutoScaleMode.None;
                FormBorderStyle = FormBorderStyle.None;
                ShowInTaskbar = false;
                StartPosition = FormStartPosition.Manual;
                // Make the non-activating test surface visible for the occlusion check.
                TopMost = true;
                Location = new Point(60, 60);
                Size = new Size(520, 280);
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
                Check = new CheckBox();
                Check.Text = "GuideWatchSelfTestCheck";
                Check.AccessibleName = "GuideWatchSelfTestCheck";
                Check.Location = new Point(24, 24);
                Check.Size = new Size(260, 30);
                Check.Checked = false;
                Check.CheckedChanged += delegate { CheckedChangeCount++; };
                Controls.Add(Check);

                Duplicate = new CheckBox();
                Duplicate.Text = "GuideWatchSelfTestCheck";
                Duplicate.AccessibleName = "GuideWatchSelfTestCheck";
                Duplicate.Location = new Point(24, 64);
                Duplicate.Size = new Size(260, 30);
                Duplicate.Visible = false;
                Controls.Add(Duplicate);

                Button = new Button();
                Button.Text = "GuideWatchSelfTestButton";
                Button.AccessibleName = "GuideWatchSelfTestButton";
                Button.Location = new Point(24, 104);
                Button.Size = new Size(260, 30);
                Controls.Add(Button);
            }

            public Rectangle CheckScreenBounds()
            {
                return new Rectangle(PointToScreen(Check.Location), Check.Size);
            }

            public void SetDuplicateVisible(bool visible)
            {
                Duplicate.Visible = visible;
            }
        }
    }

    internal static class WatchNative
    {
        public const int GWL_EXSTYLE = -20;

        [DllImport("user32.dll", EntryPoint = "GetWindowLongW")]
        public static extern int GetWindowLong(IntPtr hwnd, int index);
    }
}
