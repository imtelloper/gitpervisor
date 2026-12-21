# 명령 하나를 사용자 화면과 분리된 Win32 데스크톱에서 돌린다 — 그 명령과 자손이 만드는 창은 화면에 뜨지 않고 포커스도 못 뺏는다.
# 개발자가 이 PC 로 일하는 동안 창을 띄우는 시험(원격 장 수 측정 틀 · e2e)을 돌릴 때 쓴다. 창은 그 데스크톱에서 보통 창으로 살아
# WebView2 가 그리기를 줄이지 않는다(같은 칸을 창을 띄워 잰 값과 장 수 · 디코드 시간 · 뷰어 CPU 가 잡음 안에서 같았다 — 2026-12-21).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/run-on-hidden-desktop.ps1 -Cwd F:\gitpervisor -CommandLine "node tests/e2e/shard.mjs 1"
#
# 환경 변수 · 표준 출력 · 오류는 물려주고, 종료 코드는 그 명령의 것이다. 데스크톱은 마지막 프로세스가 끝나면 사라진다.
# 이 파일은 UTF-8 BOM 으로 둔다 — Windows PowerShell 5.1 은 BOM 없는 파일을 ANSI 로 읽어 한글 주석 줄이 다음 줄을 삼킨다.
param([Parameter(Mandatory = $true)][string]$CommandLine, [string]$Cwd = (Get-Location).Path, [string]$Desktop = 'gpv-quiet')
$source = @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class GpvHiddenDesktop {
  [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr security);
  [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desktop);
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct STARTUPINFO { public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
    public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
    public short wShowWindow, cbReserved2; public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError; }
  [StructLayout(LayoutKind.Sequential)] struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int pid, tid; }
  [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
  static extern bool CreateProcessW(string app, StringBuilder commandLine, IntPtr processSecurity, IntPtr threadSecurity, bool inheritHandles, uint flags, IntPtr environment, string cwd, ref STARTUPINFO startup, out PROCESS_INFORMATION process);
  [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
  [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int which);
  public static int Run(string desktop, string commandLine, string cwd) {
    IntPtr handle = CreateDesktopW(desktop, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000 /* GENERIC_ALL */, IntPtr.Zero);
    if (handle == IntPtr.Zero) throw new Exception("CreateDesktop " + Marshal.GetLastWin32Error());
    try {
      STARTUPINFO startup = new STARTUPINFO();
      startup.cb = Marshal.SizeOf(typeof(STARTUPINFO));
      startup.lpDesktop = "WinSta0\\" + desktop;
      startup.dwFlags = 0x100; // STARTF_USESTDHANDLES
      startup.hStdInput = GetStdHandle(-10); startup.hStdOutput = GetStdHandle(-11); startup.hStdError = GetStdHandle(-12);
      PROCESS_INFORMATION process;
      if (!CreateProcessW(null, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero, true, 0, IntPtr.Zero, cwd, ref startup, out process))
        throw new Exception("CreateProcess " + Marshal.GetLastWin32Error() + ": " + commandLine);
      WaitForSingleObject(process.hProcess, 0xFFFFFFFF);
      uint code; GetExitCodeProcess(process.hProcess, out code);
      CloseHandle(process.hThread); CloseHandle(process.hProcess);
      return unchecked((int)code);
    } finally { CloseDesktop(handle); }
  }
}
'@
Add-Type -TypeDefinition $source
exit [GpvHiddenDesktop]::Run($Desktop, $CommandLine, $Cwd)
