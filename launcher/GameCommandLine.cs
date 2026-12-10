using System.Runtime.InteropServices;

namespace Victory.Launcher;

public static class GameCommandLine
{
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CommandLineToArgvW(string text, out int count);
    [DllImport("kernel32.dll")]
    private static extern IntPtr LocalFree(IntPtr memory);
    public static IReadOnlyList<string> Split(string text)
    {
        if (text.IndexOfAny(['\r', '\n', '\0']) >= 0) throw new ArgumentException("Game command line must be one line.");
        if (string.IsNullOrWhiteSpace(text)) return [];
        IntPtr arguments = CommandLineToArgvW("vicio " + text, out int count);
        if (arguments == IntPtr.Zero) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        try { return Enumerable.Range(1, count - 1).Select(i => Marshal.PtrToStringUni(Marshal.ReadIntPtr(arguments, i * IntPtr.Size))!).ToArray(); }
        finally { LocalFree(arguments); }
    }
}
