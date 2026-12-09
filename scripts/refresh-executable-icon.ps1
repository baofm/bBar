param(
  [Parameter(Mandatory=$true)][string]$Executable
)
$ErrorActionPreference = 'Stop'
$executableItem = Get-Item -LiteralPath $Executable
if ($executableItem.PSIsContainer -or $executableItem.Extension -ine '.exe') {
  throw 'Expected an existing executable file'
}

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class BBarExecutableIconRefresh {
  [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
  public static extern void SHChangeNotify(uint eventId, uint flags, string item1, IntPtr item2);
}
'@

# Refresh this file and its containing Explorer view after replacing the binary.
# SHCNF_PATHW | SHCNF_FLUSH keeps notifications scoped to these paths.
[BBarExecutableIconRefresh]::SHChangeNotify(0x2000, 0x1005, $executableItem.FullName, [IntPtr]::Zero)
[BBarExecutableIconRefresh]::SHChangeNotify(0x1000, 0x1005, $executableItem.DirectoryName, [IntPtr]::Zero)
Write-Output "Refreshed executable icon: $($executableItem.FullName)"
