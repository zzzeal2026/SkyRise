using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Speech.Recognition;
using System.Text;
using System.Threading;

namespace SkyRise.Voice
{
    internal enum RunMode
    {
        Check,
        Recognize
    }

    internal sealed class Options
    {
        public RunMode Mode;
        public bool Listen;
        public string WavPath;

        public static Options Parse(string[] args)
        {
            if (args == null || args.Length == 0)
            {
                Options defaults = new Options();
                defaults.Mode = RunMode.Check;
                return defaults;
            }

            bool check = false;
            bool listen = false;
            string wavPath = null;

            for (int i = 0; i < args.Length; i++)
            {
                string arg = args[i];
                if (arg == "--check")
                {
                    if (check)
                    {
                        return null;
                    }
                    check = true;
                }
                else if (arg == "--listen")
                {
                    if (listen)
                    {
                        return null;
                    }
                    listen = true;
                }
                else if (arg == "--wav")
                {
                    if (wavPath != null || i + 1 >= args.Length)
                    {
                        return null;
                    }
                    string value = args[++i];
                    if (string.IsNullOrEmpty(value) || value.StartsWith("--", StringComparison.Ordinal))
                    {
                        return null;
                    }
                    wavPath = value;
                }
                else
                {
                    return null;
                }
            }

            if (check)
            {
                if (listen || wavPath != null)
                {
                    return null;
                }
                Options checkOptions = new Options();
                checkOptions.Mode = RunMode.Check;
                return checkOptions;
            }

            if (!listen && wavPath == null)
            {
                return null;
            }

            Options recognizeOptions = new Options();
            recognizeOptions.Mode = RunMode.Recognize;
            recognizeOptions.Listen = listen;
            recognizeOptions.WavPath = wavPath;
            return recognizeOptions;
        }
    }

    internal sealed class Mention
    {
        public string Word;
        public int Start;
        public int End;
    }

    internal static class JsonText
    {
        public static string Escape(string value)
        {
            if (string.IsNullOrEmpty(value))
            {
                return string.Empty;
            }

            StringBuilder result = new StringBuilder(value.Length + 8);
            for (int i = 0; i < value.Length; i++)
            {
                char c = value[i];
                switch (c)
                {
                    case '"':
                        result.Append("\\\"");
                        break;
                    case '\\':
                        result.Append("\\\\");
                        break;
                    case '\b':
                        result.Append("\\b");
                        break;
                    case '\f':
                        result.Append("\\f");
                        break;
                    case '\n':
                        result.Append("\\n");
                        break;
                    case '\r':
                        result.Append("\\r");
                        break;
                    case '\t':
                        result.Append("\\t");
                        break;
                    default:
                        if (c < 0x20)
                        {
                            result.Append("\\u");
                            result.Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                        }
                        else
                        {
                            result.Append(c);
                        }
                        break;
                }
            }
            return result.ToString();
        }
    }

    internal sealed class ProtocolWriter : IDisposable
    {
        private readonly StreamWriter output;
        private readonly object writeLock = new object();

        public ProtocolWriter(Stream stream)
        {
            UTF8Encoding encoding = new UTF8Encoding(false, true);
            output = new StreamWriter(stream, encoding, 4096, true);
            output.AutoFlush = false;
        }

        public void WriteReady()
        {
            WriteLine("{\"type\":\"ready\"}");
        }

        public void WriteAvailable(bool available)
        {
            WriteLine(available ? "{\"available\":true}" : "{\"available\":false}");
        }

        public void WritePartial(string text)
        {
            WriteLine("{\"type\":\"partial\",\"text\":\"" + JsonText.Escape(text) + "\"}");
        }

        public void WriteError(string message)
        {
            WriteLine("{\"type\":\"error\",\"message\":\"" + JsonText.Escape(message) + "\"}");
        }

        public void WriteFinal(string text, IList<Mention> mentions, bool hasConfidence, double confidence)
        {
            StringBuilder json = new StringBuilder();
            json.Append("{\"type\":\"final\",\"text\":\"");
            json.Append(JsonText.Escape(text));
            json.Append("\",\"mentions\":[");

            for (int i = 0; i < mentions.Count; i++)
            {
                if (i > 0)
                {
                    json.Append(',');
                }
                Mention mention = mentions[i];
                json.Append("{\"word\":\"");
                json.Append(JsonText.Escape(mention.Word));
                json.Append("\",\"start\":");
                json.Append(mention.Start.ToString(CultureInfo.InvariantCulture));
                json.Append(",\"end\":");
                json.Append(mention.End.ToString(CultureInfo.InvariantCulture));
                json.Append('}');
            }

            json.Append(']');
            if (hasConfidence)
            {
                json.Append(",\"confidence\":");
                json.Append(confidence.ToString("0.###", CultureInfo.InvariantCulture));
            }
            json.Append('}');
            WriteLine(json.ToString());
        }

        private void WriteLine(string json)
        {
            lock (writeLock)
            {
                output.Write(json);
                output.Write('\n');
                output.Flush();
            }
        }

        public void Dispose()
        {
            try
            {
                lock (writeLock)
                {
                    output.Dispose();
                }
            }
            catch
            {
            }
        }
    }

    internal static class SpeechRuntime
    {
        public const string CultureName = "zh-CN";

        public static RecognizerInfo FindZhCnRecognizer()
        {
            ReadOnlyCollection<RecognizerInfo> installed = SpeechRecognitionEngine.InstalledRecognizers();
            if (installed == null)
            {
                return null;
            }

            RecognizerInfo fallback = null;
            for (int i = 0; i < installed.Count; i++)
            {
                RecognizerInfo info = installed[i];
                if (info == null || info.Culture == null)
                {
                    continue;
                }

                string name = info.Culture.Name;
                if (string.Equals(name, CultureName, StringComparison.OrdinalIgnoreCase))
                {
                    return info;
                }
                if (fallback == null && name.StartsWith(CultureName, StringComparison.OrdinalIgnoreCase))
                {
                    fallback = info;
                }
            }
            return fallback;
        }

        public static bool IsAvailable()
        {
            RecognizerInfo info = FindZhCnRecognizer();
            if (info == null)
            {
                return false;
            }

            using (SpeechRecognitionEngine engine = new SpeechRecognitionEngine(info))
            {
                CultureInfo culture = CultureInfo.GetCultureInfo(CultureName);
                Grammar grammar = ChineseCommandGrammar.Create(culture);
                engine.LoadGrammar(grammar);
                return true;
            }
        }
    }

    internal static class WavHeader
    {
        private static int ReadFully(Stream stream, byte[] buffer, int count)
        {
            int total = 0;
            while (total < count)
            {
                int read = stream.Read(buffer, total, count - total);
                if (read <= 0)
                {
                    break;
                }
                total += read;
            }
            return total;
        }

        private static bool MatchesAscii(byte[] data, int offset, string text)
        {
            if (data == null || offset + text.Length > data.Length)
            {
                return false;
            }
            for (int i = 0; i < text.Length; i++)
            {
                if (data[offset + i] != (byte)text[i])
                {
                    return false;
                }
            }
            return true;
        }

        public static bool TryGetSampleRate(string path, out int sampleRate)
        {
            sampleRate = 0;
            try
            {
                using (FileStream stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
                {
                    if (stream.Length < 12)
                    {
                        return false;
                    }

                    byte[] riffHeader = new byte[12];
                    if (ReadFully(stream, riffHeader, riffHeader.Length) != riffHeader.Length)
                    {
                        return false;
                    }
                    if (!MatchesAscii(riffHeader, 0, "RIFF") || !MatchesAscii(riffHeader, 8, "WAVE"))
                    {
                        return false;
                    }

                    byte[] chunkHeader = new byte[8];
                    while (stream.Position + 8 <= stream.Length)
                    {
                        if (ReadFully(stream, chunkHeader, chunkHeader.Length) != chunkHeader.Length)
                        {
                            return false;
                        }

                        uint chunkSize = BitConverter.ToUInt32(chunkHeader, 4);
                        long chunkDataStart = stream.Position;

                        if (MatchesAscii(chunkHeader, 0, "fmt "))
                        {
                            if (chunkSize < 16)
                            {
                                return false;
                            }

                            byte[] format = new byte[16];
                            if (ReadFully(stream, format, format.Length) != format.Length)
                            {
                                return false;
                            }

                            int rate = BitConverter.ToInt32(format, 4);
                            if (rate < 4000 || rate > 384000)
                            {
                                return false;
                            }
                            sampleRate = rate;
                            return true;
                        }

                        long nextChunk = chunkDataStart + (long)chunkSize + (long)(chunkSize & 1u);
                        if (nextChunk > stream.Length || nextChunk < chunkDataStart)
                        {
                            return false;
                        }
                        stream.Seek(nextChunk, SeekOrigin.Begin);
                    }
                }
            }
            catch
            {
            }
            return false;
        }
    }

    internal static class ChineseCommandGrammar
    {
        private static GrammarBuilder Token(string word)
        {
            return new GrammarBuilder(word);
        }

        private static GrammarBuilder Choice(params string[] alternatives)
        {
            Choices choices = new Choices(alternatives);
            GrammarBuilder builder = new GrammarBuilder();
            builder.Append(choices);
            return builder;
        }

        private static GrammarBuilder Sequence(params GrammarBuilder[] parts)
        {
            GrammarBuilder builder = new GrammarBuilder();
            for (int i = 0; i < parts.Length; i++)
            {
                builder.Append(parts[i]);
            }
            return builder;
        }

        private static GrammarBuilder Alternatives(params GrammarBuilder[] alternatives)
        {
            Choices choices = new Choices();
            for (int i = 0; i < alternatives.Length; i++)
            {
                choices.Add(alternatives[i]);
            }
            GrammarBuilder builder = new GrammarBuilder();
            builder.Append(choices);
            return builder;
        }

        private static GrammarBuilder BuildPositions()
        {
            return Alternatives(
                Token("右边"),
                Token("右侧"),
                Token("右面"),
                Token("右方"),
                Sequence(Token("右边"), Token("去")),
                Sequence(Token("右侧"), Token("去")),
                Sequence(Token("右面"), Token("去")),

                Token("下面"),
                Token("下边"),
                Token("下方"),
                Token("底下"),
                Token("底部"),
                Sequence(Token("下面"), Token("去")),
                Sequence(Token("下边"), Token("去")),
                Sequence(Token("下方"), Token("去")),
                Sequence(Token("底下"), Token("去")),

                Token("上面"),
                Token("上边"),
                Token("上方"),
                Token("顶部"),
                Token("顶上"),
                Sequence(Token("上面"), Token("去")),
                Sequence(Token("上边"), Token("去")),
                Sequence(Token("上方"), Token("去")),
                Sequence(Token("顶部"), Token("去")),

                Token("左边"),
                Token("左侧"),
                Token("左面"),
                Token("左方"),
                Sequence(Token("左边"), Token("去")),
                Sequence(Token("左侧"), Token("去")),
                Sequence(Token("左面"), Token("去")));
        }

        public static Grammar Create(CultureInfo culture)
        {
            CultureInfo previousCulture = Thread.CurrentThread.CurrentCulture;
            Thread.CurrentThread.CurrentCulture = culture;
            try
            {
                Choices commands = new Choices();

                GrammarBuilder subject = Choice("把", "将");
                GrammarBuilder pronoun = Choice("这个", "那个");
                GrammarBuilder verb = Choice("放", "移", "移动", "挪", "改");
                GrammarBuilder preposition = Choice("到", "在", "至");
                GrammarBuilder de = Token("的");
                GrammarBuilder wait = Token("等等");
                GrammarBuilder positions = BuildPositions();
                GrammarBuilder approach = Choice("往", "向", "朝");
                GrammarBuilder axis = Choice("右", "右面", "右边", "下", "下面", "下边", "上", "上面", "上边", "左", "左面", "左边");
                GrammarBuilder shortAxis = Choice("右", "左", "上", "下");
                GrammarBuilder shiftVerb = Choice("移", "挪");

                // 双指代移动：把这个放到那个右边/下面/上面/左边。
                GrammarBuilder twoMentions = Sequence(subject, pronoun, verb, preposition, pronoun);
                commands.Add(Sequence(twoMentions, positions));
                commands.Add(Sequence(twoMentions, de, positions));

                GrammarBuilder twoMentionsNoSubject = Sequence(pronoun, verb, preposition, pronoun);
                commands.Add(Sequence(twoMentionsNoSubject, positions));
                commands.Add(Sequence(twoMentionsNoSubject, de, positions));

                // 单指代移动：把这个放到下面。
                GrammarBuilder oneMention = Sequence(subject, pronoun, verb, preposition);
                commands.Add(Sequence(oneMention, positions));
                commands.Add(Sequence(oneMention, de, positions));
                commands.Add(Sequence(subject, pronoun, verb, positions));

                GrammarBuilder oneMentionNoSubject = Sequence(pronoun, verb, preposition);
                commands.Add(Sequence(oneMentionNoSubject, positions));
                commands.Add(Sequence(oneMentionNoSubject, de, positions));
                commands.Add(Sequence(pronoun, verb, positions));

                // 直接改口：放下面、改到下方、等等放下面。
                GrammarBuilder bareMove = Sequence(verb, positions);
                GrammarBuilder bareMoveWithPreposition = Sequence(verb, preposition, positions);
                commands.Add(bareMove);
                commands.Add(bareMoveWithPreposition);
                commands.Add(Sequence(wait, bareMove));
                commands.Add(Sequence(wait, bareMoveWithPreposition));

                // 方向性常用说法：向右移、往下放、朝上、右移。
                GrammarBuilder directionOnly = Sequence(approach, axis);
                GrammarBuilder directionWithVerb = Sequence(approach, axis, verb);
                GrammarBuilder shortShift = Sequence(shortAxis, shiftVerb);
                commands.Add(directionOnly);
                commands.Add(directionWithVerb);
                commands.Add(Sequence(wait, directionOnly));
                commands.Add(Sequence(wait, directionWithVerb));
                commands.Add(shortShift);
                commands.Add(Sequence(wait, shortShift));

                // 停止与取消。
                commands.Add(Token("停止"));
                commands.Add(Token("取消"));
                commands.Add(Token("停"));
                commands.Add(Token("停下"));
                commands.Add(Token("算了"));
                commands.Add(Token("不要了"));
                commands.Add(Token("结束"));
                commands.Add(Sequence(Token("停止"), Token("操作")));
                commands.Add(Sequence(Token("取消"), Token("操作")));
                commands.Add(Sequence(Token("停"), Token("一下")));

                GrammarBuilder root = new GrammarBuilder();
                root.Culture = culture;
                root.Append(commands);

                Grammar grammar = new Grammar(root);
                grammar.Name = "SkyRiseChineseCommands";
                grammar.Enabled = true;
                return grammar;
            }
            finally
            {
                Thread.CurrentThread.CurrentCulture = previousCulture;
            }
        }
    }

    internal static class RecognitionText
    {
        public static string Normalize(RecognitionResult result)
        {
            if (result == null)
            {
                return string.Empty;
            }

            string raw = result.Text;
            if (string.IsNullOrEmpty(raw) && result.Words != null)
            {
                StringBuilder joined = new StringBuilder();
                for (int i = 0; i < result.Words.Count; i++)
                {
                    RecognizedWordUnit word = result.Words[i];
                    if (word != null && word.Text != null)
                    {
                        joined.Append(word.Text);
                    }
                }
                raw = joined.ToString();
            }

            if (string.IsNullOrEmpty(raw))
            {
                return string.Empty;
            }

            StringBuilder normalized = new StringBuilder(raw.Length);
            for (int i = 0; i < raw.Length; i++)
            {
                char c = raw[i];
                if (!char.IsWhiteSpace(c))
                {
                    normalized.Append(c);
                }
            }
            return normalized.ToString();
        }

        private static bool IsMentionWord(string text)
        {
            return text == "这个" || text == "那个";
        }

        private static bool TryGetWordTiming(RecognitionResult result, RecognizedWordUnit word, out double startMs, out double durationMs)
        {
            startMs = 0.0;
            durationMs = 0.0;
            try
            {
                RecognizedAudio audio = result.GetAudioForWordRange(word, word);
                if (audio == null)
                {
                    return false;
                }
                startMs = audio.AudioPosition.TotalMilliseconds;
                durationMs = audio.Duration.TotalMilliseconds;
                if (double.IsNaN(startMs) || double.IsInfinity(startMs) || double.IsNaN(durationMs) || double.IsInfinity(durationMs))
                {
                    return false;
                }
                return durationMs > 0.0;
            }
            catch
            {
                return false;
            }
        }

        private static bool IsFinite(double value)
        {
            return !double.IsNaN(value) && !double.IsInfinity(value);
        }

        public static List<Mention> ExtractMentions(RecognitionResult result, double timingScale)
        {
            List<Mention> mentions = new List<Mention>();
            if (result == null || result.Words == null || result.Words.Count == 0)
            {
                return mentions;
            }
            if (!IsFinite(timingScale) || timingScale <= 0.0)
            {
                return mentions;
            }

            double baseOffsetMs;
            double audioDurationMs;
            try
            {
                if (result.Audio == null)
                {
                    return mentions;
                }
                baseOffsetMs = result.Audio.AudioPosition.TotalMilliseconds;
                audioDurationMs = result.Audio.Duration.TotalMilliseconds;
            }
            catch
            {
                return mentions;
            }
            if (!IsFinite(baseOffsetMs) || baseOffsetMs < -1.0 || !IsFinite(audioDurationMs) || audioDurationMs <= 0.0)
            {
                return mentions;
            }

            double previousMentionEndRelativeMs = -1.0;
            for (int i = 0; i < result.Words.Count; i++)
            {
                RecognizedWordUnit word = result.Words[i];
                if (word == null)
                {
                    continue;
                }

                string wordText = (word.Text ?? string.Empty).Trim();
                if (!IsMentionWord(wordText))
                {
                    continue;
                }

                // Only independent mention tokens are used. No text-length or proportional splitting is performed.
                double rawStartMs;
                double rawDurationMs;
                if (!TryGetWordTiming(result, word, out rawStartMs, out rawDurationMs))
                {
                    return new List<Mention>();
                }

                double startRelativeMs = rawStartMs * timingScale;
                double durationMs = rawDurationMs * timingScale;
                double endRelativeMs = startRelativeMs + durationMs;
                if (!IsFinite(startRelativeMs) || !IsFinite(durationMs) || !IsFinite(endRelativeMs))
                {
                    return new List<Mention>();
                }
                if (startRelativeMs < -1.0 || durationMs <= 0.0)
                {
                    return new List<Mention>();
                }
                if (startRelativeMs > audioDurationMs + 100.0 || endRelativeMs > audioDurationMs + 200.0)
                {
                    return new List<Mention>();
                }
                if (previousMentionEndRelativeMs >= 0.0 && startRelativeMs + 2.0 < previousMentionEndRelativeMs)
                {
                    return new List<Mention>();
                }
                previousMentionEndRelativeMs = endRelativeMs;

                double absoluteStartMs = baseOffsetMs + startRelativeMs;
                double absoluteEndMs = baseOffsetMs + endRelativeMs;
                if (absoluteStartMs < -1.0 || absoluteEndMs <= absoluteStartMs)
                {
                    return new List<Mention>();
                }

                int startInteger = (int)Math.Floor(Math.Max(0.0, absoluteStartMs));
                int endInteger = (int)Math.Ceiling(Math.Max(0.0, absoluteEndMs));
                if (endInteger <= startInteger)
                {
                    endInteger = startInteger + 1;
                }

                Mention mention = new Mention();
                mention.Word = wordText;
                mention.Start = startInteger;
                mention.End = endInteger;
                mentions.Add(mention);
            }

            return mentions;
        }
    }

    internal sealed class RecognitionSession
    {
        private const int ListenTimeoutMilliseconds = 12000;

        private readonly SpeechRecognitionEngine engine;
        private readonly ProtocolWriter writer;
        private readonly double wordTimingScale;
        private readonly ManualResetEvent done = new ManualResetEvent(false);
        private readonly ManualResetEvent finalHandlerDone = new ManualResetEvent(false);
        private readonly Stopwatch elapsed = new Stopwatch();
        private readonly object partialLock = new object();
        private string lastPartial = string.Empty;
        private int finalized;
        private int disconnected;
        private int timedOut;
        private int cancelIssued;
        private int finalEmitted;
        private int finalHandlerStarted;

        public RecognitionSession(SpeechRecognitionEngine engine, ProtocolWriter writer, double wordTimingScale)
        {
            this.engine = engine;
            this.writer = writer;
            this.wordTimingScale = wordTimingScale;
            engine.SpeechRecognized += OnSpeechRecognized;
            engine.SpeechHypothesized += OnSpeechHypothesized;
            engine.RecognizeCompleted += OnRecognizeCompleted;
        }

        public bool FinalEmitted
        {
            get { return Thread.VolatileRead(ref finalEmitted) != 0; }
        }

        public bool IsDisconnected
        {
            get { return Thread.VolatileRead(ref disconnected) != 0; }
        }

        public void EmitReady()
        {
            elapsed.Start();
            writer.WriteReady();
        }

        public bool WaitForCompletion()
        {
            long remaining = ListenTimeoutMilliseconds - elapsed.ElapsedMilliseconds;
            if (remaining <= 0)
            {
                return done.WaitOne(0);
            }
            return done.WaitOne((int)remaining);
        }

        public void Timeout()
        {
            Interlocked.Exchange(ref timedOut, 1);
            if (Interlocked.Exchange(ref finalized, 1) == 0)
            {
                TryCancelRecognition();
                if (!IsDisconnected)
                {
                    TryWriteError("识别超时");
                }
            }
            SignalDone();
        }

        public void FailWithError(string message)
        {
            if (Interlocked.Exchange(ref finalized, 1) == 0 && !IsDisconnected)
            {
                TryWriteError(message);
            }
            SignalDone();
        }

        public void Disconnect()
        {
            if (Interlocked.Exchange(ref disconnected, 1) == 0)
            {
                TryCancelRecognition();
                SignalDone();
            }
        }

        private void OnSpeechHypothesized(object sender, SpeechHypothesizedEventArgs e)
        {
            if (Thread.VolatileRead(ref finalized) != 0 || Thread.VolatileRead(ref disconnected) != 0)
            {
                return;
            }

            string text = RecognitionText.Normalize(e.Result);
            if (text.Length == 0)
            {
                return;
            }

            lock (partialLock)
            {
                if (string.Equals(text, lastPartial, StringComparison.Ordinal))
                {
                    return;
                }
                lastPartial = text;
            }

            try
            {
                writer.WritePartial(text);
            }
            catch (IOException)
            {
                Disconnect();
            }
            catch (ObjectDisposedException)
            {
            }
            catch
            {
            }
        }

        private void OnSpeechRecognized(object sender, SpeechRecognizedEventArgs e)
        {
            if (Interlocked.Exchange(ref finalized, 1) != 0)
            {
                return;
            }
            Interlocked.Exchange(ref finalHandlerStarted, 1);

            try
            {
                if (Thread.VolatileRead(ref disconnected) != 0)
                {
                    return;
                }

                string text = RecognitionText.Normalize(e.Result);
                List<Mention> mentions = RecognitionText.ExtractMentions(e.Result, wordTimingScale);

                bool hasConfidence = false;
                double confidence = 0.0;
                if (e.Result != null)
                {
                    float rawConfidence = e.Result.Confidence;
                    if (!float.IsNaN(rawConfidence) && !float.IsInfinity(rawConfidence) && rawConfidence >= 0.0f && rawConfidence <= 1.0f)
                    {
                        hasConfidence = true;
                        confidence = rawConfidence;
                    }
                }

                writer.WriteFinal(text, mentions, hasConfidence, confidence);
                Interlocked.Exchange(ref finalEmitted, 1);
            }
            catch (IOException)
            {
                Disconnect();
            }
            catch (ObjectDisposedException)
            {
            }
            catch
            {
                TryWriteError("语音进程发生内部错误");
            }
            finally
            {
                TryCancelRecognition();
                SignalFinalHandlerDone();
                SignalDone();
            }
        }

        private void OnRecognizeCompleted(object sender, RecognizeCompletedEventArgs e)
        {
            int state = Interlocked.Exchange(ref finalized, 1);
            if (state == 0 && !IsDisconnected)
            {
                string message;
                if (Thread.VolatileRead(ref timedOut) != 0)
                {
                    message = "识别超时";
                }
                else if (e.Error != null)
                {
                    message = "音频输入中断";
                }
                else if (e.Cancelled)
                {
                    message = "识别已取消";
                }
                else
                {
                    message = "未识别到中文命令";
                }
                TryWriteError(message);
            }
            else if (Thread.VolatileRead(ref finalHandlerStarted) != 0)
            {
                try
                {
                    finalHandlerDone.WaitOne(1500);
                }
                catch
                {
                }
            }
            SignalDone();
        }

        private void SignalDone()
        {
            try
            {
                done.Set();
            }
            catch (ObjectDisposedException)
            {
            }
        }

        private void SignalFinalHandlerDone()
        {
            try
            {
                finalHandlerDone.Set();
            }
            catch (ObjectDisposedException)
            {
            }
        }

        private void TryWriteError(string message)
        {
            if (IsDisconnected)
            {
                return;
            }
            try
            {
                writer.WriteError(message);
            }
            catch (IOException)
            {
                Disconnect();
            }
            catch
            {
            }
        }

        private void TryCancelRecognition()
        {
            if (Interlocked.Exchange(ref cancelIssued, 1) != 0)
            {
                return;
            }
            try
            {
                engine.RecognizeAsyncCancel();
            }
            catch (InvalidOperationException)
            {
            }
            catch
            {
            }
        }

        public void Dispose()
        {
            engine.SpeechRecognized -= OnSpeechRecognized;
            engine.SpeechHypothesized -= OnSpeechHypothesized;
            engine.RecognizeCompleted -= OnRecognizeCompleted;
            TryCancelRecognition();
            try
            {
                done.Close();
            }
            catch
            {
            }
            try
            {
                finalHandlerDone.Close();
            }
            catch
            {
            }
        }
    }

    internal static class StdoutProbe
    {
        private const int StandardOutputHandle = -11;
        private const uint FileTypePipe = 0x0003;
        private const int ErrorBrokenPipe = 109;
        private const int ErrorNoData = 232;
        private static readonly IntPtr InvalidHandleValue = new IntPtr(-1);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr GetStdHandle(int nStdHandle);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint GetFileType(IntPtr hFile);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool WriteFile(IntPtr hFile, IntPtr lpBuffer, uint nNumberOfBytesToWrite, out uint lpNumberOfBytesWritten, IntPtr lpOverlapped);

        public static bool IsConnected()
        {
            try
            {
                IntPtr handle = GetStdHandle(StandardOutputHandle);
                if (handle == IntPtr.Zero || handle == InvalidHandleValue)
                {
                    return false;
                }

                uint fileType = GetFileType(handle);
                if (fileType != FileTypePipe)
                {
                    return true;
                }

                uint written;
                if (WriteFile(handle, IntPtr.Zero, 0, out written, IntPtr.Zero))
                {
                    return true;
                }

                int error = Marshal.GetLastWin32Error();
                return error != ErrorBrokenPipe && error != ErrorNoData;
            }
            catch
            {
                return true;
            }
        }
    }

    internal sealed class StdoutDisconnectMonitor
    {
        private readonly Action onDisconnected;
        private readonly ManualResetEvent stop = new ManualResetEvent(false);
        private readonly Thread thread;

        public StdoutDisconnectMonitor(Action onDisconnected)
        {
            this.onDisconnected = onDisconnected;
            thread = new Thread(Run);
            thread.IsBackground = true;
            thread.Name = "SkyRiseStdoutMonitor";
        }

        public void Start()
        {
            thread.Start();
        }

        public void Stop()
        {
            stop.Set();
            if (Thread.CurrentThread != thread)
            {
                thread.Join(500);
            }
        }

        private void Run()
        {
            while (!stop.WaitOne(100))
            {
                if (!StdoutProbe.IsConnected())
                {
                    onDisconnected();
                    return;
                }
            }
        }
    }

    internal static class Program
    {
        [STAThread]
        private static int Main(string[] args)
        {
            ProtocolWriter writer = null;
            try
            {
                writer = new ProtocolWriter(Console.OpenStandardOutput());
                Options options = Options.Parse(args);
                if (options == null)
                {
                    writer.WriteError("命令行参数无效");
                    return 2;
                }

                if (options.Mode == RunMode.Check)
                {
                    bool available = false;
                    try
                    {
                        available = SpeechRuntime.IsAvailable();
                    }
                    catch
                    {
                        available = false;
                    }
                    writer.WriteAvailable(available);
                    return 0;
                }

                return RunRecognition(options, writer);
            }
            catch (IOException)
            {
                return 0;
            }
            catch
            {
                if (writer != null)
                {
                    try
                    {
                        writer.WriteError("语音进程发生内部错误");
                    }
                    catch
                    {
                    }
                }
                return 1;
            }
            finally
            {
                if (writer != null)
                {
                    writer.Dispose();
                }
            }
        }

        private static int RunRecognition(Options options, ProtocolWriter writer)
        {
            if (options.WavPath != null)
            {
                try
                {
                    string fullPath = Path.GetFullPath(options.WavPath);
                    if (!string.Equals(Path.GetExtension(fullPath), ".wav", StringComparison.OrdinalIgnoreCase))
                    {
                        writer.WriteError("测试音频必须是 WAV 文件");
                        return 2;
                    }
                    options.WavPath = fullPath;
                }
                catch
                {
                    writer.WriteError("测试音频路径无效");
                    return 2;
                }
            }

            RecognizerInfo info = null;
            try
            {
                info = SpeechRuntime.FindZhCnRecognizer();
            }
            catch
            {
                info = null;
            }
            if (info == null)
            {
                writer.WriteError("未安装中文桌面识别器");
                return 1;
            }

            SpeechRecognitionEngine engine = null;
            RecognitionSession session = null;
            StdoutDisconnectMonitor monitor = null;
            ConsoleCancelEventHandler cancelHandler = null;
            EventHandler processExitHandler = null;

            try
            {
                engine = new SpeechRecognitionEngine(info);
                Grammar grammar = ChineseCommandGrammar.Create(CultureInfo.GetCultureInfo(SpeechRuntime.CultureName));
                engine.LoadGrammar(grammar);

                int wavSampleRate = 0;
                bool hasWavSampleRate = false;
                if (options.WavPath != null)
                {
                    hasWavSampleRate = WavHeader.TryGetSampleRate(options.WavPath, out wavSampleRate);
                }

                try
                {
                    if (options.WavPath != null)
                    {
                        engine.SetInputToWaveFile(options.WavPath);
                    }
                    else
                    {
                        if (!options.Listen)
                        {
                            writer.WriteError("命令行参数无效");
                            return 2;
                        }
                        engine.SetInputToDefaultAudioDevice();
                    }
                }
                catch
                {
                    writer.WriteError(options.WavPath != null ? "无法读取测试音频" : "无法打开麦克风");
                    return 1;
                }

                double wordTimingScale = 1.0;
                if (options.WavPath != null)
                {
                    int engineRate = 0;
                    try
                    {
                        engineRate = engine.AudioFormat.SamplesPerSecond;
                    }
                    catch
                    {
                        engineRate = 0;
                    }

                    if (hasWavSampleRate && wavSampleRate > 0 && engineRate > 0)
                    {
                        wordTimingScale = (double)engineRate / (double)wavSampleRate;
                    }
                    else
                    {
                        wordTimingScale = 0.0;
                    }
                }

                session = new RecognitionSession(engine, writer, wordTimingScale);
                cancelHandler = delegate(object sender, ConsoleCancelEventArgs e)
                {
                    e.Cancel = true;
                    session.Disconnect();
                };
                processExitHandler = delegate(object sender, EventArgs e)
                {
                    session.Disconnect();
                };
                Console.CancelKeyPress += cancelHandler;
                AppDomain.CurrentDomain.ProcessExit += processExitHandler;

                monitor = new StdoutDisconnectMonitor(session.Disconnect);
                session.EmitReady();

                try
                {
                    engine.RecognizeAsync(RecognizeMode.Single);
                }
                catch
                {
                    session.FailWithError("无法开始语音识别");
                    return 1;
                }
                monitor.Start();

                if (!session.WaitForCompletion())
                {
                    session.Timeout();
                }

                if (session.FinalEmitted || session.IsDisconnected)
                {
                    return 0;
                }
                return 1;
            }
            catch (IOException)
            {
                return 0;
            }
            catch
            {
                if (session != null)
                {
                    session.FailWithError("语音进程发生内部错误");
                }
                else
                {
                    try
                    {
                        writer.WriteError("语音进程发生内部错误");
                    }
                    catch
                    {
                    }
                }
                return 1;
            }
            finally
            {
                if (monitor != null)
                {
                    monitor.Stop();
                }
                if (cancelHandler != null)
                {
                    Console.CancelKeyPress -= cancelHandler;
                }
                if (processExitHandler != null)
                {
                    AppDomain.CurrentDomain.ProcessExit -= processExitHandler;
                }
                if (session != null)
                {
                    session.Dispose();
                }
                if (engine != null)
                {
                    try
                    {
                        engine.RecognizeAsyncCancel();
                    }
                    catch
                    {
                    }
                    try
                    {
                        engine.UnloadAllGrammars();
                    }
                    catch
                    {
                    }
                    try
                    {
                        engine.Dispose();
                    }
                    catch
                    {
                    }
                }
            }
        }
    }
}
