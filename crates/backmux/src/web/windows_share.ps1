# Runs only after consent. Inputs are typed numeric values and a hex store digest.
$ErrorActionPreference = 'Stop'
$vm = '{40E0AC32-46A5-438A-A0B2-2B479E8F2E90}'
$journal = 'HKLM:\SOFTWARE\Backmux\WslSharing'
$proxy = 'HKLM:\SYSTEM\CurrentControlSet\Services\PortProxy\v4tov4\tcp'
function Read-Forward($addr) {
    if (Test-Path $proxy) { return (Get-Item $proxy).GetValue($addr) }
}
function Change-Forward($action,$plan) {
    $opts = @("listenaddress=$($plan.host)", "listenport=$($plan.port)")
    if ($action -eq 'add') { $opts += @("connectaddress=$($plan.guest)", "connectport=$($plan.port)") }
    & "$env:SystemRoot\System32\netsh.exe" interface portproxy $action v4tov4 @opts | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Port proxy change failed' }
}
function Save-Owner($plan) {
    New-ItemProperty -Path $journal -Name $owner -Value ($plan | ConvertTo-Json -Compress) -PropertyType String -Force | Out-Null
}
function Remove-Owned($plan, $keepForward = $false) {
    # Never delete by port or display name. The elevated journal owns the
    # random rule identifier and the exact netsh endpoint pair.
    $id = $plan.id
    if ($id -notmatch '^Backmux-[a-f0-9]{32}$') { throw 'Invalid ownership record' }
    if ($plan.forward -and !$keepForward) {
        $dest = Read-Forward "$($plan.host)/$($plan.port)"
        if ($dest -eq "$($plan.guest)/$($plan.port)") { Change-Forward 'delete' $plan }
    }
    if ($plan.mirrored) {
        Get-NetFirewallHyperVRule | Where-Object { $_.Name -eq $id -and $_.VMCreatorId -eq $vm -and $_.DisplayName -eq $id } |
            Remove-NetFirewallHyperVRule
    }
    Get-NetFirewallRule | Where-Object { $_.Name -eq $id -and $_.DisplayName -eq $id } | Remove-NetFirewallRule

}
function Restore-Forward($plan) {
    $key = "$($plan.host)/$($plan.port)"
    $value = Read-Forward $key
    if (!$value) { Change-Forward 'add' $plan }
    if ((Read-Forward $key) -ne "$($plan.guest)/$($plan.port)") { throw 'Cannot restore the previous forward' }
}
try {
    if (!(Test-Path $journal)) { New-Item -Path $journal -Force | Out-Null }
    $raw = (Get-Item $journal).GetValue($owner)
    $old = if ($raw) { $raw | ConvertFrom-Json }
    if ($old -and $old.id -notmatch '^Backmux-[a-f0-9]{32}$') { throw 'Invalid ownership record' }
    if ($remove) {
        if ($old) {
            Remove-Owned $old
            Remove-ItemProperty -Path $journal -Name $owner
        }
        exit 0
    }

    # Validate against live state before changing any part of the old share.
    $nic = Get-NetIPAddress -InterfaceIndex $idx -IPAddress $desktop -AddressFamily IPv4
    if ($nic.PrefixLength -ne $prefix -or (Get-NetConnectionProfile -InterfaceIndex $idx).NetworkCategory -ne 'Private') { exit 12 }
    if ((Get-NetFirewallProfile -PolicyStore ActiveStore -Name Private).Enabled -ne 'True') { exit 12 }
    $current = Read-Forward "$desktop/$port"
    $owned = $old.forward -and $desktop -eq $old.host -and $port -eq $old.port -and $current -eq "$($old.guest)/$port"
    if (!$mirrored) {
        if (($current -and !$owned) -or (Read-Forward "0.0.0.0/$port")) { exit 11 }
        $busy = Get-NetTCPConnection -State Listen | Where-Object {
            $_.LocalPort -eq $port -and ($_.LocalAddress -in @('::','0.0.0.0') -or (!$owned -and $_.LocalAddress -eq $desktop))
        }
        if ($busy) { exit 11 }
    }

    # Fresh rule IDs allow both generations to coexist through publication.
    $id = 'Backmux-' + [guid]::NewGuid().ToString('N')
    $plan = @{ id=$id; mirrored=$mirrored; host=$desktop; port=$port; guest=$guest; forward=$false }
    $reuse = !$mirrored -and $owned -and $guest -eq $old.guest
    $swapped = $false
    $published = $false
    $previousForward = $old.forward -and (Read-Forward "$($old.host)/$($old.port)") -eq "$($old.guest)/$($old.port)"
    $previousHv = if ($old.mirrored) {
        Get-NetFirewallHyperVRule | Where-Object { $_.Name -eq $old.id -and $_.VMCreatorId -eq $vm -and $_.DisplayName -eq $old.id }
    }
    try {
        if ($mirrored) {
            New-NetFirewallHyperVRule -Name $id -DisplayName $id -Direction Inbound -VMCreatorId $vm -Profiles Private -Protocol TCP -LocalPorts $port -LocalAddresses $desktop -RemoteAddresses $subnet -Action Allow | Out-Null
        }
        New-NetFirewallRule -Name $id -DisplayName $id -Direction Inbound -Action Allow -Protocol TCP -Profile Private -InterfaceAlias $nic.InterfaceAlias -LocalAddress $desktop -LocalPort $port -RemoteAddress $subnet | Out-Null
        if (!$mirrored -and !$reuse) {
            # Only a guest change on the same listener requires a swap.
            if ($owned) {
                if ((Read-Forward "$desktop/$port") -ne $current) { throw 'Forward changed' }
                Change-Forward 'delete' $old
                $swapped = $true
            }
            if (Read-Forward "$desktop/$port") { throw 'Forward collision' }
            Change-Forward 'add' $plan
            $plan.forward = $true
        }
        if (!$mirrored) {
            if ((Read-Forward "$desktop/$port") -ne "$guest/$port") { throw 'Forward verification failed' }
            $plan.forward = $true
        }
        Save-Owner $plan
        $published = $true
        if ($old) { Remove-Owned $old ($reuse -or $swapped) }
    } catch {
        # On a failed retirement the previous forward or Hyper-V rule may
        # already have been removed. The Windows rule is retired last.
        try {
            Remove-Owned $plan $reuse
        } finally {
            try {
                if ($swapped -or ($published -and $previousForward)) { Restore-Forward $old }
                if ($published -and $previousHv -and !(Get-NetFirewallHyperVRule | Where-Object Name -eq $old.id)) {
                    New-NetFirewallHyperVRule -Name $old.id -DisplayName $old.id -Direction Inbound -VMCreatorId $vm -Profiles Private -Protocol TCP -LocalPorts $old.port -LocalAddresses $old.host -RemoteAddresses $previousHv.RemoteAddresses -Action Allow | Out-Null
                }
            } finally {
                if ($published) { Save-Owner $old }
            }
        }
        throw
    }
} catch { exit 13 }
exit 0
