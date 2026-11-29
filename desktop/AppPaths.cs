using System;
using System.IO;

namespace NowSub.Desktop
{
    internal static class AppPaths
    {
        internal static string Runtime => AppContext.BaseDirectory;
        internal static string State => StateFor(Environment.ProcessPath, Runtime,
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
        internal static string Models => Path.Combine(State, "models");

        internal static string StateFor(string program, string runtime, string localAppData) =>
            string.Equals(Path.GetFileName(program), "nowsub.exe", StringComparison.OrdinalIgnoreCase)
                ? Path.Combine(localAppData, "NowSub")
                : Path.Combine(runtime, "nowsub-data");
    }
}
