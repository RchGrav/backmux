$ErrorActionPreference = 'Stop'
$private = @(Get-NetConnectionProfile | Where-Object NetworkCategory -eq 'Private' |
    ForEach-Object { Get-NetIPAddress -InterfaceIndex $_.InterfaceIndex -AddressFamily IPv4 |
        Where-Object { $_.AddressState -eq 'Preferred' -and !$_.SkipAsSource } })
if ($private.Count -ne 1) { throw 'Need exactly one Private Windows IPv4 interface. Review Network settings.' }
$nic = $private[0]
$fw = Get-NetFirewallProfile -PolicyStore ActiveStore -Name Private
if ($fw.Enabled -ne 'True') { throw 'Turn on Windows Firewall for the Private profile first.' }
$hv = 'NAT'
if ($mirrored) {
    $vm = Get-NetFirewallHyperVVMSetting -PolicyStore ActiveStore -Name '{40E0AC32-46A5-438A-A0B2-2B479E8F2E90}'
    if ($vm.Enabled -eq 'False') { throw 'WSL Hyper-V firewall is disabled. Review Windows policy.' }
    $hv = "Hyper-V inbound $($vm.DefaultInboundAction)"
}
@{ host=$nic.IPAddress; idx=$nic.InterfaceIndex; prefix=$nic.PrefixLength;
   firewall="Windows inbound $($fw.DefaultInboundAction), $hv" } | ConvertTo-Json -Compress
