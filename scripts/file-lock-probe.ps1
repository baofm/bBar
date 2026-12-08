param([Parameter(Mandatory=$true)][string]$Root)
$ErrorActionPreference='Stop'
[Console]::InputEncoding=[System.Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false)
$testRoot=[System.IO.Path]::GetFullPath($Root).TrimEnd('\')+'\'
while ($null -ne ($line=[Console]::ReadLine())) {
    $request=$line | ConvertFrom-Json
    $testPath=[System.IO.Path]::GetFullPath([string]$request.path)
    if (-not $testPath.StartsWith($testRoot,[System.StringComparison]::OrdinalIgnoreCase)) { throw 'File probe path is outside the test directory' }
    $available=$false
    $message=$null
    try {
        $stream=[System.IO.File]::Open($testPath,[System.IO.FileMode]::Open,[System.IO.FileAccess]::ReadWrite,[System.IO.FileShare]::None)
        $stream.Dispose()
        $available=$true
    } catch [System.IO.IOException] { $message=$_.Exception.Message }
    [pscustomobject]@{id=$request.id;available=$available;message=$message} | ConvertTo-Json -Compress
}
