# Inputs arrive in environment variables so model text is never run as code.
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms, UIAutomationClient, UIAutomationTypes
Add-Type -Name U -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();'
$op = $env:WF_OP; $arg = $env:WF_ARG
function Window { [System.Windows.Automation.AutomationElement]::FromHandle([W.U]::GetForegroundWindow()) }
function Items { (Window).FindAll("Descendants", [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -and -not $_.Current.IsOffscreen } | Select-Object -First 60 }
switch ($op) {
  "pick" {
    $d = New-Object System.Windows.Forms.OpenFileDialog
    $d.Filter = "GGUF models (*.gguf)|*.gguf|All files (*.*)|*.*"
    if ($d.ShowDialog() -eq "OK") { $d.FileName }
    exit
  }
  "open" {
    if ($arg -notmatch '^(https?://\S+|[A-Za-z0-9 ._-]+)$' -or $arg -match '^(cmd|powershell|pwsh|wt|regedit|format|diskpart|shutdown)(\.exe)?$') { throw "That target is not allowed" }
    Start-Process $arg; Start-Sleep -Seconds 2
  }
  "click" {
    $e = Items | Where-Object { $_.Current.Name -eq $arg } | Select-Object -First 1
    if (-not $e) { throw "No control named '$arg'" }
    $p = $null
    if ($e.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke() }
    elseif ($e.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$p)) { $p.Select() }
    else { throw "That control cannot be pressed without the mouse" }
  }
  "type" { Set-Clipboard -Value $arg; [System.Windows.Forms.SendKeys]::SendWait("^v") }
  "press" {
    $keys = @{ "enter"="{ENTER}"; "tab"="{TAB}"; "escape"="{ESC}"; "ctrl+s"="^s"; "ctrl+a"="^a"; "ctrl+l"="^l"; "ctrl+t"="^t"; "ctrl+n"="^n" }
    if (-not $keys.ContainsKey($arg)) { throw "Key not allowed" }
    [System.Windows.Forms.SendKeys]::SendWait($keys[$arg])
  }
  "look" {}
  default { throw "Unknown command" }
}
Start-Sleep -Milliseconds 500
"Window: " + (Window).Current.Name
"Controls: " + ((Items | ForEach-Object { $_.Current.Name }) -join " | ")
