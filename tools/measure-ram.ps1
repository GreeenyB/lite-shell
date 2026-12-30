# Local-only sampling. Run separately in each phase: native, try, replacement, fm-open, after-exit.
# Compare like-for-like applications and monitors. Keep CSVs; no upload.
param([ValidateSet("native","try","replacement","fm-open","after-exit")][string]$Phase="native",
      [ValidateRange(1,1000)][int]$Samples=12,
      [ValidateRange(1,300)][int]$IntervalSeconds=5,
      [string]$OutFile = ".\lite-shell-memory.csv")
$ErrorActionPreference='Stop'
$comput = Get-CimInstance Win32_ComputerSystem
for ($i=0; $i -lt $Samples; $i++) {
  $mem=Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory
  $p=Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object {
    $_.Name -match '^(lite-shell|lite-fm|explorer)(#\d+)?$'
  }
  foreach ($tag in 'lite-shell','lite-fm','explorer') {
    $rows=@($p | Where-Object { $_.Name -match ('^'+[regex]::Escape($tag)+'(#\d+)?$') })
    $pw=($rows | Measure-Object WorkingSetPrivate -Sum).Sum
    $pb=($rows | Measure-Object PrivateBytes -Sum).Sum
    [pscustomobject]@{
      Timestamp=(Get-Date).ToString('o'); Phase=$Phase; Sample=$i+1; Image=$tag
      Count=$rows.Count; PIDs=($rows.IDProcess -join ';'); PrivateWorkingSetB=[long]$pw
      PrivateBytesB=[long]$pb; SystemAvailableB=[long]$mem.AvailableBytes
      SystemUsedApproxB=([long]$comput.TotalPhysicalMemory-[long]$mem.AvailableBytes)
      SystemCommittedB=[long]$mem.CommittedBytes
    } | Export-Csv -Append -NoTypeInformation -Encoding UTF8 -LiteralPath $OutFile
  }
  if ($i+1 -lt $Samples) { Start-Sleep -Seconds $IntervalSeconds }
}
