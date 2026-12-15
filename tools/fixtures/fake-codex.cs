// Fake Codex App Server for isolated SkyRise RPC acceptance tests.
// Standard .NET Framework libraries only; reads stdin, writes stdout and one temp log.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Web.Script.Serialization;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;

internal static class FakeCodex
{
    private sealed class TurnSpec
    {
        public string CaseName = "ok";
        public string Mode = "ok";
        public string Side = "right";
        public string Source = "A";
        public string Anchor = "B";
    }

    private static readonly object OutputLock = new object();
    private static readonly object LogLock = new object();
    private static readonly object StateLock = new object();
    private static readonly Dictionary<string, bool> Threads = new Dictionary<string, bool>();

    private static int processId;
    private static int threadStarts;
    private static int turnStarts;
    private static int itemCounter;
    private static bool initializeSeen;
    private static bool initializedSeen;
    private static string logPath;
    private static StreamWriter output;

    private static int Main(string[] args)
    {
        if (args.Length > 0 && (args[0] == "--version" || args[0] == "-V"))
        {
            Console.Out.WriteLine("codex 0.0.0-fake");
            return 0;
        }

        processId = Process.GetCurrentProcess().Id;
        string overridePath = Environment.GetEnvironmentVariable("SKYRISE_FAKE_LOG");
        logPath = !String.IsNullOrEmpty(overridePath)
            ? overridePath
            : Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "fake-codex.log");
        LogEvent("start", null);

        UTF8Encoding utf8 = new UTF8Encoding(false);
        using (StreamReader input = new StreamReader(Console.OpenStandardInput(), utf8, false, 4096))
        using (StreamWriter writer = new StreamWriter(Console.OpenStandardOutput(), utf8))
        {
            output = writer;
            output.AutoFlush = true;
            output.NewLine = "\n";

            string line;
            while ((line = input.ReadLine()) != null)
            {
                if (line.Trim().Length == 0)
                {
                    continue;
                }
                try
                {
                    HandleLine(line);
                }
                catch (Exception ex)
                {
                    LogError("exception", ex.Message);
                }
            }
        }
        return 0;
    }

    private static void HandleLine(string line)
    {
        Dictionary<string, object> root = Json.Parse(line) as Dictionary<string, object>;
        if (root == null)
        {
            LogError("protocol.error", "request is not a JSON object");
            return;
        }

        string method = Json.GetString(root, "method") ?? "";
        object id;
        bool hasId = root.TryGetValue("id", out id) && id != null;
        Dictionary<string, object> parameters = Json.GetObject(root, "params");
        if (parameters == null)
        {
            parameters = new Dictionary<string, object>();
        }

        if (method == "initialize")
        {
            initializeSeen = true;
            Dictionary<string, object> ev = BaseEvent("initialize");
            ev["requestId"] = id;
            LogEvent(ev);
            if (hasId)
            {
                Dictionary<string, object> result = new Dictionary<string, object>();
                result["userAgent"] = "skyrise-fake-codex/0.2";
                SendResult(id, result);
            }
            return;
        }

        if (method == "initialized")
        {
            initializedSeen = true;
            Dictionary<string, object> ev = BaseEvent("initialized");
            LogEvent(ev);
            if (hasId)
            {
                SendResult(id, new Dictionary<string, object>());
            }
            return;
        }

        if (method == "thread/start")
        {
            HandleThreadStart(id, hasId, parameters);
            return;
        }

        if (method == "turn/start")
        {
            HandleTurnStart(id, hasId, parameters);
            return;
        }

        if (method == "turn/interrupt")
        {
            HandleTurnInterrupt(id, hasId, parameters);
            return;
        }

        if (IsThreadRelease(method))
        {
            string threadId = Json.GetString(parameters, "threadId") ?? "";
            bool removed;
            lock (StateLock)
            {
                removed = Threads.Remove(threadId);
            }
            Dictionary<string, object> ev = BaseEvent("thread/release");
            ev["method"] = method;
            ev["requestId"] = id;
            ev["threadId"] = threadId;
            ev["removed"] = removed;
            LogEvent(ev);
            if (hasId)
            {
                SendResult(id, new Dictionary<string, object>());
            }
            return;
        }

        Dictionary<string, object> unknown = BaseEvent("request");
        unknown["method"] = method;
        unknown["requestId"] = id;
        unknown["hasId"] = hasId;
        LogEvent(unknown);
        if (hasId)
        {
            SendResult(id, new Dictionary<string, object>());
        }
    }

    private static void HandleThreadStart(object id, bool hasId, Dictionary<string, object> parameters)
    {
        if (!initializeSeen || !initializedSeen)
        {
            LogError("protocol.error", "thread/start before initialize and initialized");
            if (hasId)
            {
                SendError(id, -32002, "initialize handshake incomplete");
            }
            return;
        }

        int count;
        string threadId;
        lock (StateLock)
        {
            threadStarts++;
            count = threadStarts;
            threadId = "thread-" + processId + "-" + count;
            Threads[threadId] = true;
        }

        Dictionary<string, object> ev = BaseEvent("thread/start");
        ev["requestId"] = id;
        ev["threadId"] = threadId;
        ev["threadStarts"] = count;
        ev["requestedModel"] = Json.GetString(parameters, "model") ?? "";
        ev["resultModel"] = "deepseek-flash";
        LogEvent(ev);

        if (hasId)
        {
            Dictionary<string, object> thread = new Dictionary<string, object>();
            thread["id"] = threadId;
            Dictionary<string, object> result = new Dictionary<string, object>();
            result["model"] = "deepseek-flash";
            result["thread"] = thread;
            SendResult(id, result);
        }
    }

    private static void HandleTurnStart(object id, bool hasId, Dictionary<string, object> parameters)
    {
        string threadId = Json.GetString(parameters, "threadId") ?? "";
        bool known;
        lock (StateLock)
        {
            known = Threads.ContainsKey(threadId);
        }
        if (!known)
        {
            LogError("protocol.error", "turn/start for unknown thread " + threadId);
            if (hasId)
            {
                SendError(id, -32004, "unknown thread");
            }
            return;
        }

        TurnSpec spec = ExtractTurnSpec(parameters);
        int turnCount;
        string turnId;
        lock (StateLock)
        {
            turnStarts++;
            turnCount = turnStarts;
            turnId = "turn-" + processId + "-" + turnCount;
        }

        Dictionary<string, object> ev = BaseEvent("turn/start");
        ev["requestId"] = id;
        ev["threadId"] = threadId;
        ev["turnId"] = turnId;
        ev["turnStarts"] = turnCount;
        ev["case"] = spec.CaseName;
        ev["mode"] = spec.Mode;
        ev["side"] = spec.Side;
        ev["source"] = spec.Source;
        ev["anchor"] = spec.Anchor;
        ev["requestedModel"] = Json.GetString(parameters, "model") ?? "";
        LogEvent(ev);

        if (spec.Mode == "error")
        {
            Dictionary<string, object> err = BaseEvent("turn/start.error");
            err["requestId"] = id;
            err["threadId"] = threadId;
            err["turnId"] = turnId;
            err["case"] = spec.CaseName;
            LogEvent(err);
            if (hasId)
            {
                SendError(id, -32000, "fake model failure");
            }
            return;
        }

        if (hasId)
        {
            Dictionary<string, object> turn = new Dictionary<string, object>();
            turn["id"] = turnId;
            Dictionary<string, object> result = new Dictionary<string, object>();
            result["turn"] = turn;
            SendResult(id, result);
        }

        if (spec.Mode == "slow")
        {
            int delay = 1500;
            ThreadPool.QueueUserWorkItem(delegate(object ignored)
            {
                Thread.Sleep(delay);
                try
                {
                    SendItemNotification(threadId, turnId, spec.Source, spec.Anchor, spec.Side,
                        1, false, false, false, threadId, turnId);
                    SendTurnCompleted(threadId, turnId, "completed");
                }
                catch (Exception ex)
                {
                    LogError("exception", ex.Message);
                }
            });
            return;
        }

        if (spec.Mode == "conflict")
        {
            SendItemNotification(threadId, turnId, spec.Source, spec.Anchor, "right",
                1, false, false, false, threadId, turnId);
            SendItemNotification(threadId, turnId, spec.Source, spec.Anchor, "below",
                2, false, false, false, threadId, turnId);
            SendTurnCompleted(threadId, turnId, "completed");
            return;
        }

        if (spec.Mode == "wrong-id")
        {
            string wrongTurnId = "turn-wrong-" + processId + "-" + turnCount;
            string wrongThreadId = "thread-wrong-" + processId + "-" + turnCount;
            SendItemNotification(threadId, wrongTurnId, spec.Source, spec.Anchor, "right",
                1, false, false, true, threadId, turnId);
            SendItemNotification(wrongThreadId, turnId, spec.Source, spec.Anchor, "right",
                2, false, true, false, threadId, turnId);
            SendTurnCompleted(threadId, turnId, "completed");
            return;
        }

        if (spec.Mode == "late-event")
        {
            string otherSide = spec.Side == "right" ? "below" : "right";
            SendItemNotification(threadId, turnId, spec.Source, spec.Anchor, spec.Side,
                1, false, false, false, threadId, turnId);
            SendTurnCompleted(threadId, turnId, "completed");
            ThreadPool.QueueUserWorkItem(delegate(object ignored)
            {
                Thread.Sleep(500);
                try
                {
                    SendItemNotification(threadId, turnId, spec.Source, spec.Anchor, otherSide,
                        2, true, false, false, threadId, turnId);
                }
                catch (Exception ex)
                {
                    LogError("exception", ex.Message);
                }
            });
            return;
        }

        if (spec.Mode == "mismatch")
        {
            string wrongSource = spec.Source == "A" ? "C" : "A";
            SendItemNotification(threadId, turnId, wrongSource, spec.Anchor, spec.Side,
                1, false, false, false, threadId, turnId);
            SendTurnCompleted(threadId, turnId, "completed");
            return;
        }

        SendItemNotification(threadId, turnId, spec.Source, spec.Anchor, spec.Side,
            1, false, false, false, threadId, turnId);
        SendTurnCompleted(threadId, turnId, "completed");
    }

    private static void HandleTurnInterrupt(object id, bool hasId, Dictionary<string, object> parameters)
    {
        Dictionary<string, object> ev = BaseEvent("turn/interrupt");
        ev["requestId"] = id;
        ev["threadId"] = Json.GetString(parameters, "threadId") ?? "";
        ev["turnId"] = Json.GetString(parameters, "turnId") ?? "";
        LogEvent(ev);
        if (hasId)
        {
            SendResult(id, new Dictionary<string, object>());
        }
    }

    private static bool IsThreadRelease(string method)
    {
        return method == "thread/archive" || method == "thread/delete" ||
               method == "thread/unsubscribe" || method == "thread/close";
    }

    private static void SendItemNotification(
        string notificationThreadId,
        string notificationTurnId,
        string source,
        string anchor,
        string side,
        int attempt,
        bool late,
        bool wrongThreadId,
        bool wrongTurnId,
        string actualThreadId,
        string actualTurnId)
    {
        int number = Interlocked.Increment(ref itemCounter);
        string itemId = "item-" + processId + "-" + number;

        Dictionary<string, object> item = new Dictionary<string, object>();
        item["type"] = "agentMessage";
        item["id"] = itemId;
        item["text"] = BuildCandidate(source, anchor, side);
        item["phase"] = "final_answer";

        Dictionary<string, object> parameters = new Dictionary<string, object>();
        parameters["threadId"] = notificationThreadId;
        parameters["turnId"] = notificationTurnId;
        parameters["item"] = item;

        Dictionary<string, object> message = new Dictionary<string, object>();
        message["method"] = "item/completed";
        message["params"] = parameters;

        Dictionary<string, object> ev = BaseEvent("item/completed");
        ev["threadId"] = notificationThreadId;
        ev["turnId"] = notificationTurnId;
        ev["itemId"] = itemId;
        ev["side"] = side;
        ev["source"] = source;
        ev["anchor"] = anchor;
        ev["phase"] = "final_answer";
        ev["attempt"] = attempt;
        ev["late"] = late;
        if (wrongThreadId || wrongTurnId)
        {
            ev["wrongThreadId"] = wrongThreadId;
            ev["wrongTurnId"] = wrongTurnId;
            ev["expectedThreadId"] = actualThreadId;
            ev["expectedTurnId"] = actualTurnId;
        }
        LogEvent(ev);
        SendMessage(message);
    }

    private static void SendTurnCompleted(string threadId, string turnId, string status)
    {
        Dictionary<string, object> turn = new Dictionary<string, object>();
        turn["id"] = turnId;
        turn["status"] = status;

        Dictionary<string, object> parameters = new Dictionary<string, object>();
        parameters["threadId"] = threadId;
        parameters["turn"] = turn;

        Dictionary<string, object> message = new Dictionary<string, object>();
        message["method"] = "turn/completed";
        message["params"] = parameters;

        Dictionary<string, object> ev = BaseEvent("turn/completed");
        ev["threadId"] = threadId;
        ev["turnId"] = turnId;
        ev["status"] = status;
        LogEvent(ev);
        SendMessage(message);
    }

    private static string BuildCandidate(string source, string anchor, string side)
    {
        return "{\"action\":\"move\",\"source\":" + Json.Quote(source) +
               ",\"anchor\":" + Json.Quote(anchor) +
               ",\"side\":" + Json.Quote(side) + "}";
    }

    private static TurnSpec ExtractTurnSpec(Dictionary<string, object> parameters)
    {
        string prompt = CollectInputText(parameters);
        string instruction = prompt;
        string source = "A";
        string anchor = "B";

        Dictionary<string, object> data = FindInstructionObject(prompt);
        if (data != null)
        {
            string parsedInstruction = Json.GetString(data, "instruction");
            if (!String.IsNullOrEmpty(parsedInstruction))
            {
                instruction = parsedInstruction;
            }
            Dictionary<string, object> boundSource = Json.GetObject(data, "bound_source");
            Dictionary<string, object> boundAnchor = Json.GetObject(data, "bound_anchor");
            string parsedSource = boundSource != null ? Json.GetString(boundSource, "letter") : null;
            string parsedAnchor = boundAnchor != null ? Json.GetString(boundAnchor, "letter") : null;
            if (IsBinding(parsedSource))
            {
                source = parsedSource;
            }
            if (IsBinding(parsedAnchor))
            {
                anchor = parsedAnchor;
            }
        }
        else
        {
            int dataMarker = prompt.LastIndexOf("待分类数据", StringComparison.Ordinal);
            if (dataMarker >= 0)
            {
                instruction = prompt.Substring(dataMarker);
            }
            else
            {
                int instructionMarker = prompt.LastIndexOf("\"instruction\"", StringComparison.Ordinal);
                if (instructionMarker >= 0)
                {
                    instruction = prompt.Substring(instructionMarker);
                }
            }
        }

        Match match = Regex.Match(prompt, @"\[case:([A-Za-z0-9_-]+)\]");
        string caseName = match.Success ? match.Groups[1].Value : "ok";
        string mode = "ok";
        if (caseName.StartsWith("slow", StringComparison.Ordinal))
        {
            mode = "slow";
        }
        else if (caseName.StartsWith("wrong-id", StringComparison.Ordinal))
        {
            mode = "wrong-id";
        }
        else if (caseName.StartsWith("late-event", StringComparison.Ordinal))
        {
            mode = "late-event";
        }
        else if (caseName.StartsWith("conflict", StringComparison.Ordinal))
        {
            mode = "conflict";
        }
        else if (caseName.StartsWith("mismatch", StringComparison.Ordinal))
        {
            mode = "mismatch";
        }
        else if (caseName.StartsWith("error", StringComparison.Ordinal))
        {
            mode = "error";
        }

        string side;
        if (caseName.IndexOf("below", StringComparison.Ordinal) >= 0)
        {
            side = "below";
        }
        else if (caseName.IndexOf("right", StringComparison.Ordinal) >= 0)
        {
            side = "right";
        }
        else if (instruction.IndexOf("下面", StringComparison.Ordinal) >= 0 ||
                 instruction.IndexOf("下方", StringComparison.Ordinal) >= 0 ||
                 instruction.IndexOf("下边", StringComparison.Ordinal) >= 0)
        {
            side = "below";
        }
        else
        {
            side = "right";
        }

        if (mode == "ok")
        {
            if (prompt.IndexOf("把这个放到那个下面", StringComparison.Ordinal) >= 0)
            {
                side = "below";
            }
            else if (prompt.IndexOf("把这个放到那个右边", StringComparison.Ordinal) >= 0)
            {
                side = "right";
            }
        }

        TurnSpec spec = new TurnSpec();
        spec.CaseName = caseName;
        spec.Mode = mode;
        spec.Side = side;
        spec.Source = source;
        spec.Anchor = anchor;
        return spec;
    }

    private static string CollectInputText(Dictionary<string, object> parameters)
    {
        object inputObject;
        if (parameters.TryGetValue("input", out inputObject))
        {
            string direct = inputObject as string;
            if (direct != null)
            {
                return direct;
            }
            object[] items = inputObject as object[];
            if (items != null)
            {
                StringBuilder builder = new StringBuilder();
                foreach (object item in items)
                {
                    Dictionary<string, object> entry = item as Dictionary<string, object>;
                    if (entry == null)
                    {
                        continue;
                    }
                    string text = Json.GetString(entry, "text");
                    if (text != null)
                    {
                        builder.Append(text);
                        builder.Append('\n');
                    }
                }
                if (builder.Length > 0)
                {
                    return builder.ToString();
                }
            }
        }
        return Json.Stringify(parameters);
    }

    private static Dictionary<string, object> FindInstructionObject(string text)
    {
        // The application puts its machine-readable input on the final line.
        string payload = text.TrimEnd();
        int index = payload.LastIndexOf('\n');
        return Json.Parse(payload.Substring(index + 1)) as Dictionary<string, object>;
    }

    private static bool IsBinding(string value)
    {
        return value == "A" || value == "B" || value == "C";
    }

    private static void SendMessage(Dictionary<string, object> message)
    {
        string line = Json.Stringify(message);
        lock (OutputLock)
        {
            output.WriteLine(line);
            output.Flush();
        }
    }

    private static void SendResult(object id, Dictionary<string, object> result)
    {
        Dictionary<string, object> message = new Dictionary<string, object>();
        message["id"] = id;
        message["result"] = result;
        SendMessage(message);
    }

    private static void SendError(object id, int code, string messageText)
    {
        Dictionary<string, object> error = new Dictionary<string, object>();
        error["code"] = code;
        error["message"] = messageText;
        Dictionary<string, object> message = new Dictionary<string, object>();
        message["id"] = id;
        message["error"] = error;
        SendMessage(message);
    }

    private static Dictionary<string, object> BaseEvent(string kind)
    {
        Dictionary<string, object> ev = new Dictionary<string, object>();
        ev["kind"] = kind;
        ev["pid"] = processId;
        ev["ticks"] = DateTime.UtcNow.Ticks;
        lock (StateLock)
        {
            ev["threadStarts"] = threadStarts;
            ev["turnStarts"] = turnStarts;
        }
        return ev;
    }

    private static void LogEvent(string kind, Dictionary<string, object> extra)
    {
        Dictionary<string, object> ev = BaseEvent(kind);
        if (extra != null)
        {
            foreach (KeyValuePair<string, object> pair in extra)
            {
                ev[pair.Key] = pair.Value;
            }
        }
        LogEvent(ev);
    }

    private static void LogError(string kind, string message)
    {
        Dictionary<string, object> ev = BaseEvent(kind);
        ev["message"] = message ?? "";
        LogEvent(ev);
    }

    private static void LogEvent(Dictionary<string, object> ev)
    {
        string line = Json.Stringify(ev) + "\n";
        lock (LogLock)
        {
            for (int attempt = 0; ; attempt++)
            {
                try
                {
                    using (FileStream stream = new FileStream(logPath, FileMode.Append, FileAccess.Write, FileShare.Read))
                    using (StreamWriter writer = new StreamWriter(stream, new UTF8Encoding(false)))
                    {
                        writer.Write(line);
                        writer.Flush();
                    }
                    return;
                }
                catch (IOException)
                {
                    if (attempt >= 100)
                    {
                        throw;
                    }
                    Thread.Sleep(10);
                }
            }
        }
    }

    // Test-only transport. Keep the production JSON decoder independent.
    private static class Json
    {
        public static object Parse(string text)
        {
            try { return new JavaScriptSerializer().DeserializeObject(text); }
            catch (ArgumentException e) { throw new FormatException("Invalid JSON", e); }
        }
        public static string Stringify(object value) { return new JavaScriptSerializer().Serialize(value); }
        public static string Quote(string value) { return Stringify(value ?? ""); }
        public static string GetString(Dictionary<string, object> obj, string key)
        {
            object value;
            return obj != null && obj.TryGetValue(key, out value) ? value as string : null;
        }
        public static Dictionary<string, object> GetObject(Dictionary<string, object> obj, string key)
        {
            object value;
            return obj != null && obj.TryGetValue(key, out value) ? value as Dictionary<string, object> : null;
        }
    }
}
