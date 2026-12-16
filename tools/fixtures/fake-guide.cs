using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;

namespace SkyRise.FakeGuide {
  static class Program {
    static readonly object Sync = new object();
    static readonly ManualResetEvent Toggle = new ManualResetEvent(false);
    static readonly ManualResetEvent Stop = new ManualResetEvent(false);
    static string log; static int pid, toggles;

    static int Main(string[] args) {
      if (args.Length != 1 || args[0] != "--watch") return 2;
      pid = Process.GetCurrentProcess().Id;
      log = Environment.GetEnvironmentVariable("SKYRISE_FAKE_GUIDE_LOG");
      Log("launch");
      var input = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false), true);
      var output = new StreamWriter(Console.OpenStandardOutput(), Encoding.ASCII);
      output.NewLine = "\n"; output.AutoFlush = true;
      string name = input.ReadLine();
      if (name == null) return 0;
      string mode = name.Trim().ToLowerInvariant();
      var reader = new Thread(delegate() { Read(input, mode); }) { IsBackground = true };
      reader.Start();
      Emit(output, "{\"state\":\"selecting\",\"rev\":0}");
      if (Stop.WaitOne(350)) return 0;
      string found = mode == "button"
        ? "{\"state\":\"found\",\"rev\":1,\"kind\":\"button\",\"checked\":null,\"canToggle\":false}"
        : "{\"state\":\"found\",\"rev\":1,\"kind\":\"checkbox\",\"checked\":false,\"canToggle\":true}";
      Emit(output, found);
      if (mode == "changed") {
        if (Stop.WaitOne(750)) return 0;
        found = "{\"state\":\"found\",\"rev\":2,\"kind\":\"checkbox\",\"checked\":true,\"canToggle\":true}";
        Emit(output, found);
      }
      while (true) {
        int id = WaitHandle.WaitAny(new WaitHandle[] { Toggle, Stop }, 1000);
        if (Stop.WaitOne(0)) return 0;
        if (id == 0 && mode != "button") {
          Emit(output, "{\"state\":\"applied\",\"rev\":2,\"kind\":\"checkbox\",\"checked\":true,\"canToggle\":false}");
          return 0;
        }
        Emit(output, found);
      }
    }

    static void Read(StreamReader input, string mode) {
      try {
        string line;
        while ((line = input.ReadLine()) != null) {
          if (line == "toggle 1") {
            int n = Interlocked.Increment(ref toggles);
            Log("toggle\t" + n);
            if (mode != "button") Toggle.Set();
          } else if (line == "stop") {
            Log("stop"); Stop.Set(); return;
          }
        }
      } catch (IOException) { }
      Stop.Set();
    }

    static void Emit(StreamWriter output, string json) {
      output.WriteLine(json); output.Flush(); Log("state");
    }

    static void Log(string kind) {
      if (String.IsNullOrEmpty(log)) return;
      string text = pid + "\t" + kind + "\n";
      byte[] data = Encoding.ASCII.GetBytes(text);
      lock (Sync) {
        try {
          using (var f = new FileStream(log, FileMode.Append, FileAccess.Write, FileShare.ReadWrite)) {
            f.Write(data, 0, data.Length); f.Flush();
          }
        } catch (IOException) { } catch (UnauthorizedAccessException) { }
      }
    }
  }
}
