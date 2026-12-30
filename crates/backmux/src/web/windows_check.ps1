# Verify existing Windows state without elevation before reusing a saved share.
$ErrorActionPreference = 'Stop'
$journal = 'HKLM:\SOFTWARE\Backmux\WslSharing'
if (!(Test-Path $journal)) { return }
$raw = (Get-Item $journal).GetValue($owner)
if (!$raw) { return }
$plan = $raw | ConvertFrom-Json
if ($plan.id -notmatch '^Backmux-[a-f0-9]{32}$' -or $plan.port -ne $port -or
    $plan.host -ne $desktop -or $plan.guest -ne $guest -or $plan.mirrored -ne $mirrored) { return }
$rule = Get-NetFirewallRule -Name $plan.id -PolicyStore ActiveStore -ErrorAction SilentlyContinue
if (!$rule -or $rule.Enabled -ne 'True' -or $rule.DisplayName -ne $plan.id) { return }
if ($mirrored) {
    $hv = Get-NetFirewallHyperVRule -Name $plan.id -PolicyStore ActiveStore -ErrorAction SilentlyContinue
    if (!$hv -or $hv.Enabled -ne 'True' -or $hv.DisplayName -ne $plan.id) { return }
} else {
    $proxy = 'HKLM:\SYSTEM\CurrentControlSet\Services\PortProxy\v4tov4\tcp'
    if (!$plan.forward -or !(Test-Path $proxy) -or (Get-Item $proxy).GetValue("$desktop/$port") -ne "$guest/$port") { return }
}
'OK'
