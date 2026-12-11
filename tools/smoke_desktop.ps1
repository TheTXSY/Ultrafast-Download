param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [ValidateSet('vulkan','software')][string]$Renderer='vulkan',
    [string]$TestBrowser,
    [switch]$TestFeedback,
    [switch]$TestKeyboard,
    [switch]$TestMediaInstall,
    [switch]$TestAutoSite,
    [switch]$VisibleDesktop,
    [switch]$KeepArtifacts
)
$ErrorActionPreference='Stop'
if(!$VisibleDesktop){throw 'Use tools/smoke_headless.py for offscreen checks. The Win32-specific test requires -VisibleDesktop.'}
if($TestKeyboard){$TestFeedback=$true}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class WindowCapture {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h, ref Point point);
    [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr h, uint msg, UIntPtr wParam, IntPtr lParam, uint flags, uint timeout, out UIntPtr result);
    [DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint action, uint unused, out int value, uint flags);
}
'@
[void][WindowCapture]::SetProcessDPIAware()
$packagePath=(Resolve-Path -LiteralPath $Package).Path
$scratchFolder=New-Item -ItemType Directory -Path ([IO.Path]::GetFullPath($OutputDirectory)) -Force
if($scratchFolder.Attributes -band [IO.FileAttributes]::ReparsePoint){throw 'Scratch directory must be a regular directory'}
$scratchRoot=$scratchFolder.FullName
$dataPath=Join-Path $scratchRoot ([Guid]::NewGuid().ToString('N'))
$exe=Join-Path $packagePath 'UFD.exe'
$ui=$null
$server=$null
$clipboardChanged=$false
$ownedText=''
function Wait-For($check,[string]$what,[int]$seconds=25) {
    $watch=[Diagnostics.Stopwatch]::StartNew()
    do {
        if ($ui.HasExited) { throw "Desktop exited ($($ui.ExitCode)) waiting for $what" }
        try { $value=& $check }
        catch {
            # UIA peers can disappear while the material selector replaces its controls.
            $cause=$_.Exception.GetBaseException()
            if ($cause -isnot [Runtime.InteropServices.COMException] -and $cause -isnot [Windows.Automation.ElementNotAvailableException]) {throw}
            $value=$null
        }
        if ($value) { return $value }
        Start-Sleep -Milliseconds 100
    } while ($watch.Elapsed.TotalSeconds -lt $seconds)
    throw "Timed out waiting for $what"
}
function Named([string]$name) {
    $window.FindFirst([Windows.Automation.TreeScope]::Descendants,
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$name))
}
function NamedControl([string]$name,$type) {
    $condition=[Windows.Automation.AndCondition]::new(
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$name),
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,$type))
    $window.FindFirst([Windows.Automation.TreeScope]::Descendants,$condition)
}
function Press([string]$name) {
    $element=Wait-For {$candidate=Named $name; if($candidate -and $candidate.Current.IsEnabled){$candidate}} $name
    $element.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
}
function Open-ScannerPreferences {
    $expand=Wait-For {Named '扫描器与会话权限'} 'session permissions'
    $pattern=$null
    if($expand.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern,[ref]$pattern)){
        if($pattern.Current.ExpandCollapseState -ne 'Expanded'){$pattern.Expand()}
    } elseif($expand.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){
        if($pattern.Current.ToggleState -ne 'On'){$pattern.Toggle()}
    } else {
        Press '扫描器与会话权限'
    }
}
function Capture([string]$name) {
    if(!$KeepArtifacts){return}
    Start-Sleep -Milliseconds 600
    $r=New-Object WindowCapture+Rect
    [void][WindowCapture]::GetWindowRect($ui.MainWindowHandle,[ref]$r)
    $image=[Drawing.Bitmap]::new($r.Right-$r.Left,$r.Bottom-$r.Top)
    $g=[Drawing.Graphics]::FromImage($image)
    $dc=$g.GetHdc()
    try { if(![WindowCapture]::PrintWindow($ui.MainWindowHandle,$dc,2)){throw "Capturing $name failed"} }
    finally { $g.ReleaseHdc($dc);$g.Dispose() }
    try { $image.Save((Join-Path $dataPath "$name.png"),[Drawing.Imaging.ImageFormat]::Png) } finally {$image.Dispose()}
}
function Button-Frame($element) {
    $r=New-Object WindowCapture+Rect
    [void][WindowCapture]::GetWindowRect($handle,[ref]$r)
    $b=$element.Current.BoundingRectangle
    $image=[Drawing.Bitmap]::new($r.Right-$r.Left,$r.Bottom-$r.Top)
    try {
        $g=[Drawing.Graphics]::FromImage($image)
        $dc=$g.GetHdc()
        try {if(![WindowCapture]::PrintWindow($handle,$dc,2)){throw 'Window capture failed'}}
        finally {$g.ReleaseHdc($dc);$g.Dispose()}
        $region=[Drawing.Rectangle]::new([int]($b.Left-$r.Left+4),[int]($b.Top-$r.Top+4),[int]($b.Width-8),[int]($b.Height-8))
        $crop=$image.Clone($region,$image.PixelFormat)
        $stream=[IO.MemoryStream]::new()
        $hash=[Security.Cryptography.SHA256]::Create()
        try {$crop.Save($stream,[Drawing.Imaging.ImageFormat]::Png);return [BitConverter]::ToString($hash.ComputeHash($stream.ToArray()))}
        finally {$hash.Dispose();$crop.Dispose();$stream.Dispose()}
    } finally {$image.Dispose()}
}
function Send-TestKeys([string]$keys){
    if([WindowCapture]::GetForegroundWindow() -ne $handle){throw 'Test window does not own keyboard focus'}
    [System.Windows.Forms.SendKeys]::SendWait($keys)
}
function Send-Mouse([int]$x,[int]$y,[int[]]$messages){
    $target=New-Object WindowCapture+Point
    $target.X=$x
    $target.Y=$y
    if(![WindowCapture]::ScreenToClient($handle,[ref]$target)){throw 'Cannot map screen position to UFD'}
    $packed=[IntPtr](($target.Y -shl 16) -bor ($target.X -band 0xffff))
    # Route native mouse messages through the real window at a client coordinate.
    # This exercises Avalonia hit testing without racing the shared desktop cursor.
    foreach($msg in $messages){
        $flags=if($msg -eq 0x201){[UIntPtr]1}else{[UIntPtr]::Zero}
        $result=[UIntPtr]::Zero
        if([WindowCapture]::SendMessageTimeoutW($handle,$msg,$flags,$packed,2,2500,[ref]$result) -eq [IntPtr]::Zero){throw 'Window did not process mouse event'}
    }
}
function Click-Point([int]$x,[int]$y,[scriptblock]$verify){
    Send-Mouse $x $y @(0x200,0x201,0x202)
    if($verify){& $verify}
}
function Check-PointerStates($item){
    Start-Sleep -Milliseconds 400
    $b=$item.Current.BoundingRectangle
    $name=$item.Current.Name
    $win=$window.Current.BoundingRectangle
    $x=[int]($b.Right-4)
    $y=[int]($b.Top+$b.Height/2)
    if($item.Current.IsOffscreen -or $b.Height -lt 36){throw "Pointer target is clipped or too small: $name $b"}
    Send-Mouse ($win.Left+14) ($win.Top+85) @(0x200)
    Start-Sleep -Milliseconds 220
    $idle=Button-Frame $item
    # Refresh the simulated move while sampling. The OS can send a leave
    # independently when the physical desktop cursor is outside the target.
    $hover=$idle
    for($frame=0; $frame -lt 8 -and $hover -eq $idle; $frame++){
        Send-Mouse $x $y @(0x200)
        Start-Sleep -Milliseconds 22
        $hover=Button-Frame $item
    }
    Send-Mouse $x $y @(0x201)
    try {
        $pressed=$idle
        for($frame=0; $frame -lt 7 -and ($pressed -eq $idle -or $pressed -eq $hover); $frame++){
            Start-Sleep -Milliseconds 32
            $pressed=Button-Frame $item
        }
        if($pressed -eq $idle -or $pressed -eq $hover){throw "Missing pressed state for $name"}
    } finally {
        Send-Mouse $x $y @(0x202)
    }
    Write-Output "PASS mouse press on $name ($b). Hover frame captured: $($idle -ne $hover)."
}
function Test-NavigationTargets {
    # Use native mouse coordinates; UIA Invoke would also succeed on an undersized button.
    $names=@('素材','采集','设置','下载')
    $headings=@('素材选择','网站与批量','传输与安全','下载工作台')
    foreach($edge in @('top','bottom','left','right')){
        for($i=0;$i -lt $names.Count;$i++){
            $item=Wait-For {Named $names[$i]} 'navigation target'
            $b=$item.Current.BoundingRectangle
            if($b.Width -lt 44 -or $b.Height -lt 44){throw "Small hit area for $($names[$i]): $b"}
            $x=$b.Left+$b.Width/2
            $y=$b.Top+$b.Height/2
            switch($edge){
                top {$y=$b.Top+2}
                bottom {$y=$b.Bottom-2}
                left {$x=$b.Left+2}
                right {$x=$b.Right-2}
            }
            try {Click-Point $x $y {$null=Wait-For {Named $headings[$i]} "$($names[$i]) at $edge" 4}}
            catch {
                Capture 'missed-hit'
                $elements=$window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
                $hit=[Windows.Automation.AutomationElement]::FromPoint([Windows.Point]::new($x,$y))
                Write-Output "Windows UIA at test point: $($hit.Current.ControlType.ProgrammaticName) $($hit.Current.Name), rect $($hit.Current.BoundingRectangle)"
                Write-Output "Click $x,$y in $b. Visible controls: $((@($elements | Where-Object {-not $_.Current.IsOffscreen} | ForEach-Object {$_.Current.Name}) | Where-Object {$_} | Select-Object -First 32) -join ' / ')"
                throw
            }
        }
    }
    Write-Output "PASS 16 native navigation edge clicks at window width $($window.Current.BoundingRectangle.Width)."
}
try {
    [void][IO.Directory]::CreateDirectory($dataPath)
    $beforePath=$env:PATH
    try {
        if($TestAutoSite -or (-not $TestBrowser -and -not $TestMediaInstall)){$env:PATH=Join-Path $env:SystemRoot 'System32'}
        $ui=Start-Process -FilePath $exe -ArgumentList @('--data-dir',('"' + $dataPath + '"'),'--renderer',$Renderer) -PassThru
    } finally {$env:PATH=$beforePath}
    $handle=Wait-For {$ui.Refresh(); if($ui.MainWindowHandle -ne [IntPtr]::Zero){$ui.MainWindowHandle}} 'window'
    $window=[Windows.Automation.AutomationElement]::FromHandle($handle)
    1..5 | ForEach-Object { Press '继续阅读' }
    if($TestAutoSite) {
        $toggle=Wait-For {Named '需要时自动获取站点解析组件（约 24.3 MiB）'} 'optional compatibility choice'
        $pref=$toggle.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        if($pref.Current.ToggleState -ne 'Off'){throw 'Automatic installation must be opt-in'}
        $pref.Toggle()
    }
    Press '我同意，开始使用'
    $null=Wait-For {Named '识别链接'} 'dashboard'
    Capture 'downloads'
    if($TestFeedback){Test-NavigationTargets}
    if($TestAutoSite) {
        $field=Wait-For {$window.FindFirst([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::AutomationIdProperty,'ufd-link'))} 'fresh link input'
        $field.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue('https://www.youtube.com/watch?v=aqz-KE-bpKQ')
        Press '识别链接'
        $null=Wait-For {
            $rows=$window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,[Windows.Automation.ControlType]::CheckBox))
            $names=@($rows | ForEach-Object {$_.Current.Name})
            ($names -like '*p.mp4').Count -gt 0 -and ($names -like '*音轨*').Count -gt 0
        } 'automatic site enablement followed by selectable video and audio' 180
        Capture 'auto-site-materials'
        if (Test-Path -LiteralPath (Join-Path $dataPath 'components/ffmpeg-9.1-win-x64')) {throw 'Resolver install fetched transcoding tools'}
        Press '关闭窗口'
        if(!$ui.WaitForExit(9000) -or $ui.ExitCode -ne 0){throw 'Auto-site test shutdown failed'}
        Write-Output 'PASS fresh desktop, opt-in, automatic compatibility download and selectable public video and audio.'
        return
    }
    Press '素材'
    $null=Wait-For {Named '前往下载'} 'empty materials'
    Press '采集'
    $null=Wait-For {Named '识别批量链接'} 'collection'
    Capture 'collect'
    Press '设置'
    if($TestFeedback){Check-PointerStates (Wait-For {Named '外观与存储'} 'appearance button')}
    else{Press '外观与存储'}
    $null=Wait-For {Named '减少动态效果'} 'motion preference'
    Press '传输与安全'
    Press 'Lite'
    $null=Wait-For {if(Test-Path -LiteralPath (Join-Path $dataPath 'settings.toml')){(Get-Content (Join-Path $dataPath 'settings.toml') -Raw).Contains('performance = "lite"')}} 'stored preference'
    Capture 'preferences'
    Press '下载'
    Press '识别链接'
    $null=Wait-For {Named '请粘贴完整链接。本地文件可以从「本地素材」导入。'} 'inline validation'
    # Verify player discovery, checkbox selection, IPC and final bytes on loopback.
    $fixture=Join-Path $dataPath 'fixture'
    [void][IO.Directory]::CreateDirectory($fixture)
    [IO.File]::WriteAllText((Join-Path $fixture 'index.html'),'<title>Presentation materials</title><a download href="notes.txt">notes.txt</a><a download href="agenda.txt">agenda.txt</a><script>videojs("v").src({src:"intro.mp4",type:"video/mp4"}); new Audio("theme.wav");</script>')
    [IO.File]::WriteAllText((Join-Path $fixture 'notes.txt'),'Notes for the presentation.')
    [IO.File]::WriteAllText((Join-Path $fixture 'agenda.txt'),'Agenda for the presentation.')
    [IO.File]::WriteAllBytes((Join-Path $fixture 'theme.wav'),[Convert]::FromBase64String('UklGRiYAAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YQIAAAAAAA=='))
    $portLog=Join-Path $dataPath 'fixture.stdout'
    $serverArgs=@('-u','-m','http.server','0','--bind','127.0.0.1','--directory',('"' + $fixture + '"'))
    if($TestFeedback){
        Add-Type -AssemblyName System.Windows.Forms
        $fixtureServer=Join-Path $dataPath 'fixture_server.py'
        [IO.File]::WriteAllText($fixtureServer,@'
import os, sys, time
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
os.chdir(sys.argv[1])
class Handler(SimpleHTTPRequestHandler):
    def copyfile(self, source, output):
        if self.path != "/transfer.txt":
            return super().copyfile(source, output)
        while block := source.read(65536):
            output.write(block)
            output.flush()
            time.sleep(.10)
    def do_GET(self):
        if self.path in ("/motion.html", "/reduced.html"):
            end = time.monotonic() + 25
            while not Path(self.path[1:] + ".release").exists() and time.monotonic() < end:
                time.sleep(.05)
        super().do_GET()
s = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print("port", s.server_port, flush=True)
s.serve_forever()
'@)
        $serverArgs=@('-u',('"' + $fixtureServer + '"'),('"' + $fixture + '"'))
    }
    $server=Start-Process -FilePath (Get-Command python).Source -ArgumentList $serverArgs -WindowStyle Hidden -RedirectStandardOutput $portLog -RedirectStandardError (Join-Path $dataPath 'fixture.stderr') -PassThru
    $port=Wait-For {if((Get-Content -Raw $portLog) -match 'port (\d+)'){ $matches[1] }} 'fixture port'
    Press '设置'
    if($TestFeedback){Check-PointerStates (Wait-For {Named '扫描器与会话权限'} 'scanner disclosure header')}
    else{Open-ScannerPreferences}
    $defender=Wait-For {Named '调用本机 Microsoft Defender 检查文件'} 'Defender preference'
    $scanToggle=$defender.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
    if($scanToggle.Current.ToggleState -ne 'Off'){throw 'Defender scanning should require opt-in'}
    if($TestFeedback){Check-PointerStates $defender}else{$scanToggle.Toggle()}
    $null=Wait-For {(Get-Content -LiteralPath (Join-Path $dataPath 'settings.toml') -Raw) -match 'defender_scan = true'} 'saved Defender preference'
    Open-ScannerPreferences
    $defender=Wait-For {Named '调用本机 Microsoft Defender 检查文件'} 'Defender preference after save'
    $scanToggle=$defender.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
    if($scanToggle.Current.ToggleState -ne 'On'){throw 'Scanner control did not reflect the saved setting'}
    if($TestFeedback){
        $b=$defender.Current.BoundingRectangle
        Click-Point ($b.Left+13) ($b.Top+$b.Height/2)
    } else {$scanToggle.Toggle()}
    $null=Wait-For {(Get-Content -LiteralPath (Join-Path $dataPath 'settings.toml') -Raw) -match 'defender_scan = false'} 'restored test scanner preference'
    Open-ScannerPreferences
    $private=Wait-For {Named '允许本次会话访问本地网络'} 'local access'
    $private.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
    Press '下载'
    $inputField=Wait-For {$window.FindFirst([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::AutomationIdProperty,'ufd-link'))} 'link input'
    if($TestFeedback){
        $animations=0
        if(![WindowCapture]::SystemParametersInfoW(0x1042,0,[ref]$animations,0)){throw 'Cannot read Windows animation preference'}
        foreach($sample in @('motion','reduced')){
            Press '设置'
            if($sample -eq 'reduced'){
                Press '外观与存储'
                $opt=Wait-For {Named '减少动态效果'} 'motion setting'
                $opt.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
                $null=Wait-For {(Get-Content -LiteralPath (Join-Path $dataPath 'settings.toml') -Raw) -match 'reduced_motion = true'} 'motion setting persisted'
            }
            if($TestKeyboard){
                Send-TestKeys '^l'
                $field=Wait-For {$el=[Windows.Automation.AutomationElement]::FocusedElement;if($el.Current.AutomationId -eq 'ufd-link'){$el}} 'Ctrl+L focused link'
            } else {
                Press '下载'
                $field=Wait-For {Named '资源链接'} 'inspection input'
            }
            $pageName="$sample.html"
            Copy-Item -LiteralPath (Join-Path $fixture 'index.html') -Destination (Join-Path $fixture $pageName)
            $field.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue("http://127.0.0.1:$port/$pageName")
            if($TestKeyboard){Send-TestKeys '{ENTER}'}else{Press '识别链接'}
            $null=Wait-For {Named '正在识别资源'} 'pending inspection'
            $pending=Named '识别链接'
            if(!$pending -or $pending.Current.IsEnabled){throw 'Inspection must disable duplicate submission'}
            Start-Sleep -Milliseconds 400
            $frames=@(1..6 | ForEach-Object {Button-Frame $pending;Start-Sleep -Milliseconds 80} | Select-Object -Unique)
            $moving=$sample -eq 'motion' -and $animations -ne 0
            if(($frames.Count -gt 1) -ne $moving){throw "Unexpected activity frames for $sample (distinct $($frames.Count), system $animations)"}
            Write-Output "PASS $sample button, $($frames.Count) distinct frames, system animation value $animations."
            [IO.File]::WriteAllText((Join-Path $fixture "$pageName.release"),'go')
            $null=Wait-For {Named 'notes.txt'} 'inspection finished'
        }
        if($TestKeyboard){Send-TestKeys '%1'}else{Press '下载'}
        $inputField=Wait-For {Named '资源链接'} 'return to downloads'
        Press '设置'
        Press '外观与存储'
        $option=Wait-For {Named '减少动态效果'} 'restore test motion'
        $option.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
        $null=Wait-For {(Get-Content -LiteralPath (Join-Path $dataPath 'settings.toml') -Raw) -match 'reduced_motion = false'} 'normal motion restored'
        Press '传输与安全'
        Press '下载'
        $inputField=Wait-For {Named '资源链接'} 'link input after settings'
    }
    $inputField.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue("http://127.0.0.1:$port/index.html")
    Press '识别链接'
    $checkBox=[Windows.Automation.ControlType]::CheckBox
    $selection=Wait-For {NamedControl 'notes.txt' $checkBox} 'discovered notes.txt'
    $null=Wait-For {Named 'intro.mp4'} 'native video material'
    $song=Wait-For {NamedControl 'theme.wav' $checkBox} 'native audio material'
    if($TestFeedback){
        Check-PointerStates (Wait-For {Named '音频'} 'audio filter')
        $song=Wait-For {NamedControl 'theme.wav' $checkBox} 'audio row after filter'
        if(Named 'notes.txt'){throw 'Audio filter left a non-audio row'}
        Check-PointerStates $song
        $null=Wait-For {
            $current=NamedControl 'theme.wav' $checkBox
            $current -and $current.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq 'On'
        } 'selection by clicking row whitespace'
        Press '全部'
        $song=Wait-For {NamedControl 'theme.wav' $checkBox} 'audio row after returning to all'
        if($song.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -ne 'On'){throw 'Filter lost selected audio'}
        $selection=Wait-For {NamedControl 'notes.txt' $checkBox} 'restored notes'
    } else {$song.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()}
    $selection.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
    Capture 'materials'
    Press '下载所选'
    $file=Join-Path $dataPath 'Downloads/notes.txt'
    $null=Wait-For {Test-Path -LiteralPath $file} 'downloaded file'
    if((Get-FileHash $file).Hash -ne (Get-FileHash (Join-Path $fixture 'notes.txt')).Hash -or (Test-Path (Join-Path $dataPath 'Downloads/agenda.txt'))){throw 'Material selection or checksum mismatch'}
    $audioFile=Join-Path $dataPath 'Downloads/theme.wav'
    $null=Wait-For {Test-Path -LiteralPath $audioFile} 'selected native audio download'
    if((Get-FileHash $audioFile).Hash -ne (Get-FileHash (Join-Path $fixture 'theme.wav')).Hash -or (Test-Path (Join-Path $dataPath 'Downloads/intro.mp4'))){throw 'Audio selection or checksum mismatch'}
    Press '查看队列'
    $null=Wait-For {Named '已完成'} 'completed task'
    Capture 'completed'
    if($TestFeedback){
        [IO.File]::WriteAllText((Join-Path $fixture 'transfer.txt'),('x' * 4194304))
        $field=Wait-For {Named '资源链接'} 'link for measured transfer'
        $field.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue("http://127.0.0.1:$port/transfer.txt")
        Press '直接下载'
        $speed=Wait-For {$el=$window.FindFirst([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::AutomationIdProperty,'ufd-speed'));if($el -and $el.Current.Name -match '^[1-9].*/s$'){$el.Current.Name}} 'measured nonzero speed'
        if($KeepArtifacts){
            Start-Sleep -Milliseconds 1300
            Capture 'dual-tone-progress'
        }
        Check-PointerStates (Wait-For {Named '暂停'} 'pause action')
        $resume=Wait-For {Named '继续'} 'pause acknowledged'
        $b=$resume.Current.BoundingRectangle
        Click-Point ($b.Right-4) ($b.Top+$b.Height/2) {$null=Wait-For {Named '暂停'} 'resume acknowledged'}
        Capture 'transfer'
        $dest=Join-Path $dataPath 'Downloads/transfer.txt'
        $null=Wait-For {Test-Path -LiteralPath $dest} 'transfer completion' 60
        if((Get-FileHash $dest).Hash -ne (Get-FileHash (Join-Path $fixture 'transfer.txt')).Hash){throw 'Throttled transfer checksum mismatch'}
        Write-Output "PASS real transfer readout $speed and completed file checksum."
    }
    if(-not $TestBrowser) {
        [IO.File]::WriteAllBytes((Join-Path $fixture 'held.wav'), [IO.File]::ReadAllBytes((Join-Path $fixture 'theme.wav')))
        Press '设置'
        Press '加强安全'
        $null=Wait-For {(Get-Content -LiteralPath (Join-Path $dataPath 'settings.toml') -Raw) -match 'security = "enhanced"'} 'saved enhanced security'
        Press '下载'
        $inputField=Wait-For {$window.FindFirst([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::AutomationIdProperty,'ufd-link'))} 'link input for held download'
        $inputField.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue("http://127.0.0.1:$port/held.wav")
        Press '直接下载'
        $null=Wait-For {Named '重新检查'} 'held file retry action'
        if(Test-Path -LiteralPath (Join-Path $dataPath 'Downloads/held.wav')){throw 'Enhanced download was released without a scanner'}
        if($TestFeedback){
            Press '查看队列'
            $queue=Wait-For {NamedControl '待确认' ([Windows.Automation.ControlType]::Button)} 'held queue filter'
            Check-PointerStates $queue
            $null=Wait-For {if((Named '重新检查') -and !(Named 'notes.txt')){$true}} 'held queue excludes completed'
            Check-PointerStates (Wait-For {Named '重新检查'} 'held task action')
            $null=Wait-For {Named '待确认'} 'held after rechecking'
        }
        Capture 'awaiting-scan'
    }
    if ($TestBrowser) {
        Add-Type -AssemblyName System.Windows.Forms
        $previousClipboard=[System.Windows.Forms.Clipboard]::GetDataObject()
        $share="学校演讲 http://127.0.0.1:$port/agenda.txt 分享"
        $ownedText=$share
        Set-Clipboard -Value $share
        $clipboardChanged=$true
        $inputField.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue('')
        Press '粘贴并下载'
        $agenda=Join-Path $dataPath 'Downloads/agenda.txt'
        $null=Wait-For {Test-Path -LiteralPath $agenda} 'clipboard one-click download'
        if ((Get-FileHash $agenda).Hash -ne (Get-FileHash (Join-Path $fixture 'agenda.txt')).Hash) {throw 'Clipboard transfer checksum mismatch'}
        Press '设置'
        Press '组件与连接'
        $null=Wait-For {Named '扩展站点支持'} 'integrated media support installer'
        if ($TestMediaInstall) {
            Press '扩展站点支持'
            Press '取消安装'
            $null=Wait-For {Named '安装已取消'} 'cancellation acknowledgment'
            Press '扩展站点支持'
            $null=Wait-For {Named '校验站点组件'} 'completed media installation' 180
            $null=Wait-For {Named '站点兼容组件已就绪。'} 'installed media capabilities'
        }
        Press '开始本机配对'
        $ownedText=Wait-For {$value=Get-Clipboard -Raw; if($value -match '^[a-f0-9]{32}$'){$value}} 'test pairing code'
        [IO.File]::WriteAllText((Join-Path $fixture 'slides.txt'),'Browser handoff fixture.')
        [IO.File]::WriteAllText((Join-Path $fixture 'dynamic.html'), @'
<!doctype html><meta charset=utf-8><title>Dynamic fixture</title><style>dynamic-card {display:block}</style>
<dynamic-card></dynamic-card><input type=password value='not-in-archive'>
<script>fetch('notes.txt').then(r=>r.text()).then(t=>{
const root=document.querySelector('dynamic-card').attachShadow({mode:'open'});
root.innerHTML='<style>.demo {border-radius:8px;background:url(picture.png)}</style><details open><summary>Details</summary><p class=demo></p><img src=picture.png></details>';
root.querySelector('p').textContent=t;
});</script>
'@)
        [IO.File]::WriteAllBytes((Join-Path $fixture 'picture.png'),[Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNwmr0BAAKwAY45dvIxAAAAAElFTkSuQmCC'))
        $ownedText | node (Join-Path $PSScriptRoot 'smoke_extension.cjs') $TestBrowser (Join-Path $packagePath 'browser-extension') $dataPath "http://127.0.0.1:$port/slides.txt" "http://127.0.0.1:$port/dynamic.html"
        if ($LASTEXITCODE -ne 0) {throw 'Real browser handoff failed'}
        $slides=Join-Path $dataPath 'Downloads/slides.txt'
        $null=Wait-For {Test-Path -LiteralPath $slides} 'browser one-click download'
        if ((Get-FileHash $slides).Hash -ne (Get-FileHash (Join-Path $fixture 'slides.txt')).Hash) {throw 'Browser transfer checksum mismatch'}
        $capture=Wait-For {
            $snapshots=Join-Path $dataPath 'Downloads/网页快照'
            if(Test-Path -LiteralPath $snapshots){
                $index=Get-ChildItem -LiteralPath $snapshots -Recurse -File -Filter index.html | Select-Object -First 1
                if($index){Get-ChildItem -LiteralPath $index.Directory.FullName -File -Filter 'page-*.html' | Select-Object -First 1}
            }
        } 'dynamic offline archive'
        $archiveHtml=Get-Content -LiteralPath $capture.FullName -Raw
        if($archiveHtml -notmatch 'Notes for the presentation' -or $archiveHtml -notmatch 'border-radius' -or $archiveHtml -notmatch 'assets/.+picture.png' -or $archiveHtml -match '<script|not-in-archive|fetch\('){throw 'Dynamic archive does not preserve safe rendered content'}
    }
    $transform=$window.GetCurrentPattern([Windows.Automation.TransformPattern]::Pattern)
    if($transform.Current.CanResize){
        $transform.Resize(700,520)
        Press '采集'
        Press '站点采集'
        $null=Wait-For {Named '查找资源'} 'compact site workflow'
        Press '素材'
        Press '下载'
        Capture 'compact'
        $button=Named '识别链接'
        if(!$button -or $button.Current.IsOffscreen){throw 'Primary action is clipped in compact layout'}
        $reading=Named '传输状态'
        if(!$reading){throw 'Compact layout lost the transfer meter'}
        $transform.Resize(500,520)
        $null=Wait-For {$window.Current.BoundingRectangle.Width -lt 610} 'narrow window'
        foreach($name in @('识别链接','种子文件','采集','设置')){
            $item=Wait-For {Named $name} "narrow action $name"
            $bounds=$item.Current.BoundingRectangle
            if($item.Current.IsOffscreen -or $bounds.Width -lt 12 -or $bounds.Right -gt $window.Current.BoundingRectangle.Right){throw "Narrow action is clipped: $name"}
        }
        Press '素材'
        $null=Wait-For {Named '下载所选'} 'narrow materials and selection'
        Capture 'narrow-materials'
        Press '下载'
        Capture 'narrow'
        if($TestFeedback){Test-NavigationTargets}
    }
    if($Renderer -eq 'vulkan'){
        $loaded=@($ui.Modules | ForEach-Object ModuleName)
        if($loaded -notcontains 'vulkan-1.dll' -or $loaded -contains 'av_libglesv2.dll'){throw 'Unexpected graphics backend modules'}
    }
    Press '关闭窗口'
    if(-not $ui.WaitForExit(9000)){throw 'Window did not finish shutdown'}
    if($ui.ExitCode -ne 0){throw "Desktop exit $($ui.ExitCode)"}
    Write-Output "PASS $Renderer, real window, consent, scanner preference, settings persistence, native player selection, verified downloads, shutdown."
} finally {
    try {
        if($clipboardChanged -and (Get-Clipboard -Raw) -ceq $ownedText) {
            if ($previousClipboard) {[System.Windows.Forms.Clipboard]::SetDataObject($previousClipboard,$true)}
            else {[System.Windows.Forms.Clipboard]::Clear()}
        }
    } finally {
        try {
            foreach($process in @($server,$ui)) {
                if(!$process){continue}
                try {
                    if(!$process.HasExited -and (!$process.CloseMainWindow() -or !$process.WaitForExit(8000))){
                        $process.Kill()
                        if(!$process.WaitForExit(5000)){throw 'Test process did not stop'}
                    }
                } finally {$process.Dispose()}
            }
        } finally {
            if($KeepArtifacts){Write-Output "Artifacts: $dataPath"}
            elseif(Test-Path -LiteralPath $dataPath){
                $testRoot=Get-Item -LiteralPath $dataPath -Force
                if($testRoot.FullName -ne $dataPath -or $testRoot.Parent.FullName -ne $scratchRoot -or
                    ($testRoot.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                    (Get-ChildItem -LiteralPath $testRoot.FullName -Recurse -Force -Attributes ReparsePoint -ErrorAction Stop | Select-Object -First 1)){
                    throw "Refusing to recursively remove unexpected test path: $dataPath"
                }
                Remove-Item -LiteralPath $testRoot.FullName -Recurse -Force
            }
        }
    }
}
