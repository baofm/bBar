param([Parameter(Mandatory=$true)][string]$Identifier,[switch]$Identity)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
if ($Identity) {
  $registration = Get-ItemProperty -LiteralPath "HKCU:\Software\Classes\AppUserModelId\$Identifier"
  @{displayName=$registration.DisplayName;iconUri=$registration.IconUri;exists=(Test-Path -LiteralPath $registration.IconUri)} | ConvertTo-Json -Compress
  exit
}
[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime] | Out-Null
$notifications=[Windows.UI.Notifications.ToastNotificationManager]::History.GetHistory($Identifier)
$items=@(foreach($notification in $notifications) { $notification.Content.GetXml() })
ConvertTo-Json -InputObject $items -Compress
