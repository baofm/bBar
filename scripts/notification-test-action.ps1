$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$title = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,'bBar SDK 通知验收')
$button = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,'验收动作')
$deadline=[DateTime]::UtcNow.AddSeconds(8)
while ([DateTime]::UtcNow -lt $deadline) {
  $element=[System.Windows.Automation.AutomationElement]::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$title)
  if ($null -ne $element) {
    for ($index=0; $index -lt 6 -and $null -ne $element; $index++) {
      $action=$element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$button)
      if ($null -ne $action) {
        $pattern=$action.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
        $pattern.Invoke()
        Write-Output 'INVOKED'
        exit 0
      }
      $element=[System.Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($element)
    }
  }
  Start-Sleep -Milliseconds 100
}
Write-Output 'NOT_VISIBLE'
exit 2
