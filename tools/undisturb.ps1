# 关掉 Windows 11 的「勿扰」（新装的机器头一个小时自己开着，通知不弹）
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]; $id = 'SystemSettings_Notifications_QuietHours_MuteNotification_Enabled_ToggleSwitch'
Start-Process ms-settings:notifications
for ($i = 0; $i -lt 20; $i++) {
  Start-Sleep 1
  $e = $A::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Descendants, (New-Object System.Windows.Automation.PropertyCondition($A::AutomationIdProperty, $id)))
  if ($e) { $t = $e.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern); if ($t.Current.ToggleState -eq 'On') { $t.Toggle(); Start-Sleep 1 }; "do not disturb: $($t.Current.ToggleState)"; break }
}
Get-Process SystemSettings -ErrorAction SilentlyContinue | Stop-Process -Force
exit 0
