using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Victory.Launcher;

// A console attachment independent of the child's redirected standard handles.
internal sealed class PseudoConsoleProcess : IDisposable
{
    private IntPtr console;
    private FileStream? consoleInput;
    private PrecacheJob? job;
    internal bool HasConsole => console != IntPtr.Zero;
    internal bool OwnsTree => job is not null;
    internal Process Process { get; private set; } = null!;
    internal Stream Input { get; private set; } = null!;
    internal StreamReader Output { get; private set; } = null!;
    internal StreamReader Error { get; private set; } = null!;
    internal StreamReader ConsoleOutput { get; private set; } = null!;

    internal void Start(ProcessStartInfo start, bool attachConsole = true, bool ownTree = false)
    {
        if (start.UseShellExecute || !start.RedirectStandardInput || !start.RedirectStandardOutput || !start.RedirectStandardError)
            throw new ArgumentException("Pseudoconsole capture requires three redirected standard streams.", nameof(start));
        if (start.ArgumentList.Count != 0 && start.Arguments.Length != 0)
            throw new InvalidOperationException("Specify either ArgumentList or Arguments, not both.");
        var child = this;
        var handles = new List<SafeFileHandle>();
        SafeFileHandle Keep(SafeFileHandle handle) { handles.Add(handle); return handle; }
        (SafeFileHandle Read, SafeFileHandle Write) Pipe(bool inherited)
        {
            var security = new SecurityAttributes { Length = Marshal.SizeOf<SecurityAttributes>(), InheritHandle = inherited };
            if (!CreatePipe(out var read, out var write, ref security, 0)) throw NativeError();
            return (Keep(read), Keep(write));
        }
        IntPtr attributes = IntPtr.Zero, inheritedHandles = IntPtr.Zero, environment = IntPtr.Zero;
        bool attributesInitialized = false;
        ProcessInformation created = default;
        try
        {
            var input = Pipe(true);
            var output = Pipe(true);
            var error = Pipe(true);
            foreach (var parent in new[] { input.Write, output.Read, error.Read })
                if (!SetHandleInformation(parent, 1, 0)) throw NativeError();
            if (ownTree) child.job = new PrecacheJob();
            if (attachConsole)
            {
                var terminalInput = Pipe(false);
                var terminalOutput = Pipe(false);
                Marshal.ThrowExceptionForHR(CreatePseudoConsole(new Coord { X = 240, Y = 60 }, terminalInput.Read,
                    terminalOutput.Write, 0, out child.console));
                child.consoleInput = new FileStream(terminalInput.Write, FileAccess.Write);
                child.ConsoleOutput = new StreamReader(new FileStream(terminalOutput.Read, FileAccess.Read), Encoding.UTF8);
                handles.Remove(terminalInput.Write);
                handles.Remove(terminalOutput.Read);
            }

            int attributeCount = attachConsole ? 2 : 1;
            nuint size = 0;
            InitializeProcThreadAttributeList(IntPtr.Zero, attributeCount, 0, ref size);
            attributes = Marshal.AllocHGlobal(checked((int)size));
            if (!InitializeProcThreadAttributeList(attributes, attributeCount, 0, ref size)) throw NativeError();
            attributesInitialized = true;
            if (attachConsole && !UpdateProcThreadAttribute(attributes, 0, (IntPtr)0x20016, child.console, (nuint)IntPtr.Size, IntPtr.Zero, IntPtr.Zero)) throw NativeError();
            inheritedHandles = Marshal.AllocHGlobal(IntPtr.Size * 3);
            var standardHandles = new[] { input.Read, output.Write, error.Write };
            for (int i = 0; i < standardHandles.Length; i++) Marshal.WriteIntPtr(inheritedHandles, i * IntPtr.Size, standardHandles[i].DangerousGetHandle());
            if (!UpdateProcThreadAttribute(attributes, 0, (IntPtr)0x20002, inheritedHandles, (nuint)(IntPtr.Size * 3), IntPtr.Zero, IntPtr.Zero)) throw NativeError();
            var startup = new StartupInfoEx
            {
                StartupInfo = new StartupInfo
                {
                    Size = Marshal.SizeOf<StartupInfoEx>(), Flags = 0x100,
                    Input = input.Read.DangerousGetHandle(), Output = output.Write.DangerousGetHandle(), Error = error.Write.DangerousGetHandle()
                },
                Attributes = attributes
            };
            string environmentText = string.Join('\0', start.Environment.Where(pair => pair.Value is not null)
                .OrderBy(pair => pair.Key, StringComparer.OrdinalIgnoreCase).Select(pair => pair.Key + "=" + pair.Value)) + "\0\0";
            environment = Marshal.StringToHGlobalUni(environmentText);
            string arguments = start.ArgumentList.Count == 0 ? start.Arguments : string.Join(" ", start.ArgumentList.Select(Quote));
            var command = new StringBuilder(Quote(start.FileName) + (arguments.Length == 0 ? "" : " " + arguments));
            // Suspended startup keeps the PID stable until Process has opened its own handle.
            if (!CreateProcessW(start.FileName, command, IntPtr.Zero, IntPtr.Zero, true, 0x80000u | 0x400u | 0x4u | (attachConsole ? 0u : CreateNoWindow),
                environment, string.IsNullOrEmpty(start.WorkingDirectory) ? null : start.WorkingDirectory, ref startup, out created)) throw NativeError();
            child.job?.Attach(created.Process);
            child.Process = Process.GetProcessById(created.ProcessId);
            _ = child.Process.SafeHandle;
            child.Input = new FileStream(input.Write, FileAccess.Write);
            child.Output = new StreamReader(new FileStream(output.Read, FileAccess.Read), start.StandardOutputEncoding ?? Encoding.UTF8);
            child.Error = new StreamReader(new FileStream(error.Read, FileAccess.Read), start.StandardErrorEncoding ?? Encoding.UTF8);
            handles.Remove(input.Write);
            handles.Remove(output.Read);
            handles.Remove(error.Read);
            if (ResumeThread(created.Thread) == uint.MaxValue) throw NativeError();
            return;
        }
        catch
        {
            if (created.Process != IntPtr.Zero) TerminateProcess(created.Process, 1);
            child.Dispose();
            throw;
        }
        finally
        {
            if (created.Thread != IntPtr.Zero) CloseHandle(created.Thread);
            if (created.Process != IntPtr.Zero) CloseHandle(created.Process);
            if (attributesInitialized) DeleteProcThreadAttributeList(attributes);
            if (attributes != IntPtr.Zero) Marshal.FreeHGlobal(attributes);
            if (inheritedHandles != IntPtr.Zero) Marshal.FreeHGlobal(inheritedHandles);
            if (environment != IntPtr.Zero) Marshal.FreeHGlobal(environment);
            foreach (var handle in handles) handle.Dispose();
        }
    }

    private static string Quote(string text)
    {
        var result = new StringBuilder("\"");
        int slashes = 0;
        foreach (char value in text)
        {
            if (value == '\\') { slashes++; continue; }
            result.Append('\\', slashes * (value == '"' ? 2 : 1));
            slashes = 0;
            if (value == '"') result.Append('\\');
            result.Append(value);
        }
        return result.Append('\\', slashes * 2).Append('"').ToString();
    }

    internal async Task StopTreeAsync()
    {
        if (job is not null) await job.StopAsync();
        await OwnedProcess.StopTreeAsync(Process);
    }

    internal void CloseConsole()
    {
        Interlocked.Exchange(ref consoleInput, null)?.Dispose();
        IntPtr value = Interlocked.Exchange(ref console, IntPtr.Zero);
        if (value != IntPtr.Zero) ClosePseudoConsole(value);
    }

    internal Task PumpConsoleAsync(Action<string> output) => Task.Run(async () =>
    {
        var line = new StringBuilder();
        var buffer = new char[4096];
        int state = 0;
        bool carriageReturn = false;
        while (await ConsoleOutput.ReadAsync(buffer) is int count && count != 0)
        {
            for (int i = 0; i < count; i++)
            {
                char value = buffer[i];
                // Consume VT commands only on this terminal stream. In particular,
                // do not interpret UTF-8 continuation bytes as C1 control codes.
                if (state == 1)
                {
                    state = value switch { '[' => 2, ']' or 'P' or '^' or '_' => 3, >= ' ' and <= '/' => 5, _ => 0 };
                    continue;
                }
                if (state == 2) { if (value is >= '@' and <= '~') state = 0; continue; }
                if (state == 3) { if (value == '\a') state = 0; else if (value == '\x1b') state = 4; continue; }
                if (state == 4) { state = value == '\\' ? 0 : value == '\x1b' ? 4 : 3; continue; }
                if (state == 5) { if (value is >= '0' and <= '~') state = 0; continue; }
                if (value == '\x1b') { state = 1; continue; }
                if (value is '\r' or '\n')
                {
                    if (value != '\n' || !carriageReturn) { output(line.ToString()); line.Clear(); }
                    carriageReturn = value == '\r';
                    continue;
                }
                carriageReturn = false;
                if (value == '\t' || !char.IsControl(value)) line.Append(value);
            }
        }
        if (line.Length != 0) output(line.ToString());
    });

    public void Dispose()
    {
        job?.Dispose();
        Input?.Dispose();
        Output?.Dispose();
        Error?.Dispose();
        // Failure paths have no drain task. Closing the reader first prevents a
        // pre-24H2 ClosePseudoConsole from waiting for an unserviced output pipe.
        ConsoleOutput?.Dispose();
        CloseConsole();
        Process?.Dispose();
    }

    private static Win32Exception NativeError() => new(Marshal.GetLastWin32Error());
    [StructLayout(LayoutKind.Sequential)] private struct Coord { internal short X, Y; }
    [StructLayout(LayoutKind.Sequential)] private struct SecurityAttributes
    { internal int Length; internal IntPtr Descriptor; [MarshalAs(UnmanagedType.Bool)] internal bool InheritHandle; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] private struct StartupInfo
    {
        internal int Size; internal IntPtr Reserved, Desktop, Title;
        internal int X, Y, Width, Height, CountX, CountY, Fill, Flags;
        internal short ShowWindow, ReservedSize; internal IntPtr ReservedData, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)] private struct StartupInfoEx { internal StartupInfo StartupInfo; internal IntPtr Attributes; }
    [StructLayout(LayoutKind.Sequential)] private struct ProcessInformation { internal IntPtr Process, Thread; internal int ProcessId, ThreadId; }
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CreatePipe(out SafeFileHandle read, out SafeFileHandle write, ref SecurityAttributes security, uint size);
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetHandleInformation(SafeFileHandle handle, uint mask, uint flags);
    private const uint CreateNoWindow = 0x08000000;
    [DllImport("kernel32.dll")] private static extern int CreatePseudoConsole(Coord size, SafeFileHandle input, SafeFileHandle output, uint flags, out IntPtr console);
    [DllImport("kernel32.dll")] private static extern void ClosePseudoConsole(IntPtr console);
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, uint flags, ref nuint size);
    [DllImport("kernel32.dll", SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr attribute, IntPtr value, nuint size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")] private static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CreateProcessW(string application, StringBuilder command, IntPtr processSecurity, IntPtr threadSecurity,
        [MarshalAs(UnmanagedType.Bool)] bool inheritHandles, uint flags, IntPtr environment, string? directory, ref StartupInfoEx startup, out ProcessInformation process);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll")] [return: MarshalAs(UnmanagedType.Bool)] private static extern bool TerminateProcess(IntPtr process, uint code);
}

