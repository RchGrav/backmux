"""Exercise the elevated script under Windows PowerShell with in-memory cmdlets only."""
from pathlib import Path
import re
import shutil
import subprocess

ps = shutil.which("pwsh") or "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"
script = (Path(__file__).resolve().parents[1] / "crates/backmux/src/web/windows_share.ps1").read_text()
# Replace OS entry points before PowerShell sees the script. Do not elevate.
script = script.replace('& "$env:SystemRoot\\System32\\netsh.exe"', "TestNetsh")
assert "netsh.exe" not in script and "Start-Process" not in script
script = re.sub(r'\b((?:Get|Remove|New|Test)-(?:Net\w+|Item\w*|Path))\b', r'Mock\1', script)
script = script.replace('exit ', 'return ')
fixture = r"""
$ErrorActionPreference = 'Stop'
$owner = 'fixture'
$desktop = '192.168.0.2'
$subnet = '192.168.0.0/24'
$guest = '172.22.1.2'
$port = 8443
$idx = 7
$prefix = 24
$mirrored = $false
$remove = $false
$script:rules = @{user='user'}
$script:hv = @{}
$script:fw = @{'192.168.0.2/55'='172.23.5.4/55'}
$script:reg = @{}
function MockTest-Path { return $true }
function MockGet-Item($path) {
    $obj = [PSCustomObject]@{isJournal=($path -eq $journal)}
    Add-Member -InputObject $obj -MemberType ScriptMethod -Name GetValue -Value {
        param($key)
        if ($this.isJournal) {return $script:reg[$key]}
        return $script:fw[$key]
    }
    return $obj
}
function MockNew-ItemProperty($Value) {
    if ($journalFail) { throw 'cannot publish' }
    $script:reg[$owner]=$Value
}
function MockRemove-ItemProperty { $script:reg.Remove($owner) }
function MockGet-NetIPAddress { @{PrefixLength=24; InterfaceAlias='Private test'} }
function MockGet-NetConnectionProfile {
    if ($wrongProfile) { return @{NetworkCategory='Public'} }
    @{NetworkCategory='Private'}
}
function MockGet-NetFirewallProfile { @{Enabled='True'} }
function MockGet-NetTCPConnection { if ($busy) { @{LocalAddress='0.0.0.0';LocalPort=$port} } }
function MockNew-NetFirewallRule($Name,$Profile,$LocalAddress,$LocalPort,$RemoteAddress) {
    if ($fail -or $Profile -ne 'Private' -or $LocalAddress -ne $desktop -or $LocalPort -ne $port -or $RemoteAddress -ne $subnet) {throw 'rule'}
    $script:rules[$Name]=$Name
}
function MockNew-NetFirewallHyperVRule($Name,$Profiles,$LocalPorts) {
    if ($Profiles -ne 'Private' -or $LocalPorts -ne $port) {throw 'HV rule'}
    $script:hv[$Name]=$Name
}
function MockGet-NetFirewallRule { foreach ($k in $script:rules.Keys) { @{Name=$k;DisplayName=$k} } }
function MockGet-NetFirewallHyperVRule { foreach ($k in $script:hv.Keys) { @{Name=$k;DisplayName=$k;VMCreatorId=$vm} } }
function MockRemove-NetFirewallRule {
    end {
        foreach ($r in $input) {
            if ($r.Name -eq $rejectRemove) {throw 'rule removal denied'}
            $script:rules.Remove($r.Name)
        }
    }
}
function MockRemove-NetFirewallHyperVRule { end { foreach ($r in $input) { $script:hv.Remove($r.Name) } } }
function TestNetsh {
    $key="$($plan.host)/$($plan.port)"
    if ($action -eq 'add' -and $rejectGuest -eq $plan.guest) { $script:LASTEXITCODE=1; return }
    if ($action -eq 'add') { $script:fw[$key]="$($plan.guest)/$($plan.port)" }
    else { $script:fw.Remove($key) }
    $script:LASTEXITCODE=0
}
function Invoke-Fixture {
"""
cases = r"""
}
function Check($condition,$label) { if (!$condition) { throw "failed $label" } }
$busy=$true
Check ((Invoke-Fixture) -eq 11) 'busy'
$busy=$false
$fail=$true
Check ((Invoke-Fixture) -eq 13 -and $fw.Count -eq 1) 'rollback'
$fail=$false
Check ((Invoke-Fixture) -eq 0 -and $fw.Count -eq 2) 'NAT'
$original=$reg[$owner]
$priorId=($original | ConvertFrom-Json).id
function Check-Previous {
    Check ($reg[$owner] -eq $original -and $rules.Count -eq 2 -and $rules.ContainsKey($priorId)) 'original journal and rule'
    Check ($fw.Count -eq 2 -and $fw['192.168.0.2/8443'] -eq '172.22.1.2/8443') 'original forward'
}
$port=9443
$busy=$true
Check ((Invoke-Fixture) -eq 11) 'replacement busy'
Check-Previous
$busy=$false
$wrongProfile=$true
Check ((Invoke-Fixture) -eq 12) 'profile change'
Check-Previous
$wrongProfile=$false
$fail=$true
Check ((Invoke-Fixture) -eq 13) 'replacement firewall failure'
Check-Previous
$fail=$false
$rejectRemove=$priorId
Check ((Invoke-Fixture) -eq 13) 'old rule retirement failure'
Check-Previous
$rejectRemove=$null
$journalFail=$true
Check ((Invoke-Fixture) -eq 13) 'new port journal failure'
Check-Previous
$port=8443
Check ((Invoke-Fixture) -eq 13) 'reuse journal failure'
Check-Previous
$guest='172.22.2.4'
Check ((Invoke-Fixture) -eq 13) 'guest migration journal failure'
Check-Previous
$journalFail=$false
$rejectGuest=$guest
Check ((Invoke-Fixture) -eq 13) 'guest migration add failure'
Check-Previous
$rejectGuest=$null
Check ((Invoke-Fixture) -eq 0 -and $fw['192.168.0.2/8443'] -eq '172.22.2.4/8443') 'NAT restart'
$port=9443
Check ((Invoke-Fixture) -eq 0 -and !$fw.ContainsKey('192.168.0.2/8443')) 'port change'
$fw['192.168.0.2/9443']='172.24.1.1/123'
$remove=$true
Check ((Invoke-Fixture) -eq 0 -and $fw.Count -eq 2 -and $rules.Count -eq 1) 'replaced forward preserved'
$remove=$false
Check ((Invoke-Fixture) -eq 11) 'existing foreign forward'
$mirrored=$true
$port=8443
Check ((Invoke-Fixture) -eq 0 -and $hv.Count -eq 1 -and $rules.Count -eq 2) 'mirrored'
$savedHv=$reg[$owner]
$fail=$true
$port=9443
Check ((Invoke-Fixture) -eq 13 -and $reg[$owner] -eq $savedHv -and $hv.Count -eq 1 -and $rules.Count -eq 2) 'mirrored rollback'
$fail=$false
$remove=$true
Check ((Invoke-Fixture) -eq 0 -and !$hv.Count -and $rules.Count -eq 1 -and $rules.user -eq 'user' -and $fw.Count -eq 2) 'disable'
'Windows sharing fixture passed'
"""
subprocess.run([ps, "-NoProfile", "-NonInteractive", "-Command", fixture + script + cases], check=True)

# Exercise the actual consent wrapper with a denied launch. No child is run.
source = (Path(__file__).resolve().parents[1] / "crates/backmux/src/web/windows.rs").read_text()
wrapper = source.split('$encoded = ', 1)[1].split('"#,', 1)[0]
wrapper = wrapper.replace('{{', '{').replace('}}', '}').replace("Start-Process", "DenyLaunch")
assert "RunAs" in wrapper and "Start-Process" not in wrapper
stub = "function DenyLaunch { throw 'cancelled' }\n$body='exit 0'\n$encoded = "
result = subprocess.run([ps, "-NoProfile", "-NonInteractive", "-Command", stub + wrapper])
assert result.returncode == 10, result.returncode
print("Windows consent refusal passed")
