param([Parameter(Mandatory=$true)][int]$RootProcessId)
$ErrorActionPreference = 'Stop'
$all = @(Get-CimInstance Win32_Process)
$ids = [System.Collections.Generic.HashSet[int]]::new()
[void]$ids.Add($RootProcessId)
do {
  $added = $false
  foreach ($item in $all) {
    if ($ids.Contains([int]$item.ParentProcessId) -and $ids.Add([int]$item.ProcessId)) { $added = $true }
  }
} while ($added)
$counters = @{}
Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids.Contains([int]$_.IDProcess) } | ForEach-Object { $counters[[int]$_.IDProcess] = $_ }
$rows = @($all | Where-Object { $ids.Contains([int]$_.ProcessId) } | ForEach-Object {
  $role = 'host'
  $profile = $null
  if ($_.Name -eq 'msedgewebview2.exe') {
    $role = 'browser'
    if ($_.CommandLine -match '--type=([^\s]+)') { $role = $Matches[1] }
    if ($_.CommandLine -match '--utility-sub-type=([^\s]+)') { $role = $Matches[1] }
    if ($_.CommandLine -match '--user-data-dir="([^"]+)"') { $profile = $Matches[1] }
  }
  $counter = $counters[[int]$_.ProcessId]
  if (-not $counter) { throw "Missing memory counter for process $($_.ProcessId)" }
  [pscustomobject]@{
    pid = $_.ProcessId; parent = $_.ParentProcessId; name = $_.Name; role = $role; profile = $profile
    workingSetBytes = [long]$counter.WorkingSet
    privateWorkingSetBytes = [long]$counter.WorkingSetPrivate
    privateCommitBytes = [long]$counter.PrivateBytes
  }
})
[pscustomobject]@{
  time = [DateTime]::UtcNow.ToString('o'); processes = $rows; processCount = $rows.Count
  privateWorkingSetBytes = ($rows | Measure-Object privateWorkingSetBytes -Sum).Sum
  privateCommitBytes = ($rows | Measure-Object privateCommitBytes -Sum).Sum
  workingSetBytes = ($rows | Measure-Object workingSetBytes -Sum).Sum
} | ConvertTo-Json -Compress -Depth 5
