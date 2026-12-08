param(
  [Parameter(Mandatory=$true)][int]$ProcessId,
  [Parameter(Mandatory=$true)][string]$OutputDirectory,
  [ValidateRange(1,1440)][int]$Minutes = 480,
  [ValidateRange(1,60)][int]$IntervalSeconds = 60
)
$ErrorActionPreference = 'Stop'
$rootProcess = Get-Process -Id $ProcessId
$rootStarted = $rootProcess.StartTime.ToUniversalTime()
$rootPath = $rootProcess.Path
$output = [System.IO.Path]::GetFullPath($OutputDirectory)
[System.IO.Directory]::CreateDirectory($output) | Out-Null
$samples = Join-Path $output 'process-tree.jsonl'
if (Test-Path -LiteralPath $samples) { throw 'Use a new output directory for each measurement run.' }
$encoding = [System.Text.UTF8Encoding]::new($false)
$previous = @{}
$began = [DateTime]::UtcNow
$last = $began
$count = 0
$endedEarly = $false
while (([DateTime]::UtcNow - $began).TotalMinutes -lt $Minutes) {
  $rootProcess = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
  if (-not $rootProcess -or $rootProcess.StartTime.ToUniversalTime() -ne $rootStarted) { $endedEarly = $true; break }
  $now = [DateTime]::UtcNow
  $all = @(Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name)
  $ids = [System.Collections.Generic.HashSet[int]]::new()
  [void]$ids.Add($ProcessId)
  do {
    $added = $false
    foreach ($item in $all) {
      if ($ids.Contains([int]$item.ParentProcessId) -and $ids.Add([int]$item.ProcessId)) { $added = $true }
    }
  } while ($added)
  $rows = @()
  foreach ($id in $ids) {
    $process = Get-Process -Id $id -ErrorAction SilentlyContinue
    if (-not $process) { continue }
    $key = '{0}:{1}' -f $id,$process.StartTime.Ticks
    $cpu = $process.TotalProcessorTime.TotalSeconds
    $percent = $null
    if ($previous.ContainsKey($key)) { $percent = 100 * ($cpu - $previous[$key]) / [Math]::Max(0.001,($now - $last).TotalSeconds) / [Environment]::ProcessorCount }
    $previous[$key] = $cpu
    $rows += [pscustomobject][ordered]@{ pid=$id; name=$process.ProcessName; cpuPercent=$percent; workingSetBytes=$process.WorkingSet64; privateBytes=$process.PrivateMemorySize64; handles=$process.HandleCount }
  }
  $sample = [ordered]@{
    time=$now.ToString('o'); processes=$rows; processCount=$rows.Count
    workingSetBytes=($rows | Measure-Object -Property workingSetBytes -Sum).Sum
    privateBytes=($rows | Measure-Object -Property privateBytes -Sum).Sum
    handles=($rows | Measure-Object -Property handles -Sum).Sum
  }
  [System.IO.File]::AppendAllText($samples,($sample | ConvertTo-Json -Compress -Depth 5) + "`n",$encoding)
  $count++
  $last = $now
  Start-Sleep -Seconds $IntervalSeconds
}
$report = [ordered]@{ processId=$ProcessId; executable=$rootPath; rootStarted=$rootStarted.ToString('o'); startedAt=$began.ToString('o'); finishedAt=[DateTime]::UtcNow.ToString('o'); requestedMinutes=$Minutes; samples=$count; endedEarly=$endedEarly; samplesFile=$samples; conclusion='Measurements only. Review growth, test workload, process cleanup and sleep separately.' }
[System.IO.File]::WriteAllText((Join-Path $output 'report.json'),($report | ConvertTo-Json -Depth 5) + "`n",$encoding)
if ($endedEarly) { exit 1 }
