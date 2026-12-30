# Read-only primary-monitor work-area snapshot for a Windows smoke test.
# Run from a regular PowerShell console. No elevation or persistent setting.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
if (-not ('LiteShellQa.WorkArea' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace LiteShellQa {
    public static class WorkArea {
        [StructLayout(LayoutKind.Sequential)]
        public struct Rect {
            public int Left, Top, Right, Bottom;
            public override string ToString() {
                return String.Format("{0},{1},{2},{3}", Left, Top, Right, Bottom);
            }
        }
        [StructLayout(LayoutKind.Sequential)]
        private struct Point { public int X, Y; }
        [StructLayout(LayoutKind.Sequential)]
        private struct MonitorInfo {
            public int Size;
            public Rect Monitor, Work;
            public uint Flags;
        }
        public sealed class Result {
            public Rect Monitor, WorkArea;
            public int LeftReserved, TopReserved, RightReserved, BottomReserved;
        }
        [DllImport("user32.dll", SetLastError = true)]
        private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
        [DllImport("user32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool SystemParametersInfoW(uint action, uint parameter, out Rect result, uint flags);
        [DllImport("user32.dll")]
        private static extern IntPtr MonitorFromPoint(Point pt, uint flags);
        [DllImport("user32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GetMonitorInfoW(IntPtr monitor, ref MonitorInfo info);

        public static Result Read() {
            // PMv2 thread context; restore it even on failure.
            IntPtr previous = SetThreadDpiAwarenessContext(new IntPtr(-4));
            if (previous == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
            try {
                MonitorInfo mi = new MonitorInfo();
                mi.Size = Marshal.SizeOf(typeof(MonitorInfo));
                IntPtr monitor = MonitorFromPoint(new Point(), 1);
                if (monitor == IntPtr.Zero || !GetMonitorInfoW(monitor, ref mi) || (mi.Flags & 1) == 0)
                    throw new InvalidOperationException("Cannot confirm primary monitor.");
                Rect wa;
                // SPI_GETWORKAREA only, no SET action, no broadcast, no write.
                if (!SystemParametersInfoW(0x0030, 0, out wa, 0))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                if (wa.Left != mi.Work.Left || wa.Top != mi.Work.Top ||
                    wa.Right != mi.Work.Right || wa.Bottom != mi.Work.Bottom)
                    throw new InvalidOperationException("Work-area APIs disagree; capture again after layout settles.");
                if (wa.Left < mi.Monitor.Left || wa.Top < mi.Monitor.Top ||
                    wa.Right > mi.Monitor.Right || wa.Bottom > mi.Monitor.Bottom ||
                    wa.Right <= wa.Left || wa.Bottom <= wa.Top)
                    throw new InvalidOperationException("Unexpected work-area rectangle.");
                return new Result {
                    Monitor = mi.Monitor, WorkArea = wa,
                    LeftReserved = wa.Left - mi.Monitor.Left,
                    TopReserved = wa.Top - mi.Monitor.Top,
                    RightReserved = mi.Monitor.Right - wa.Right,
                    BottomReserved = mi.Monitor.Bottom - wa.Bottom
                };
            } finally {
                if (SetThreadDpiAwarenessContext(previous) == IntPtr.Zero)
                    throw new Win32Exception(Marshal.GetLastWin32Error());
            }
        }
    }
}
'@
}
$r = [LiteShellQa.WorkArea]::Read()
[pscustomobject]@{
    Monitor = $r.Monitor.ToString()
    WorkArea = $r.WorkArea.ToString()
    LeftReserved = $r.LeftReserved
    TopReserved = $r.TopReserved
    RightReserved = $r.RightReserved
    BottomReserved = $r.BottomReserved
}
