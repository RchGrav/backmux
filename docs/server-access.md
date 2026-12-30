# Server access

Open **Server** and press **i**. Use the arrow keys to scroll and Esc to return.
Use **Guided > Local network** for a private network. That path has no dependency on DNS, ACME, an identity provider or Windows.

## Internet

1. Set a web password. In Guided > Internet, configure a fully qualified DNS name pointing to the router, or set a publicly routable address in Public IP and enable IP Cert. Use the listener IP of this machine or a wildcard. A router's public IP usually belongs only in Public IP.
2. Keep two TCP mappings. For example, forward public 80 to Validation port 8080 and public 443 to HTTPS port 8443. Set Public HTTPS to 443. Clear it to use the listener port externally. High local ports need no privileged bind. Reserve both mappings for renewals.
3. Choose ACME staging in Guided > Internet, apply the draft with **a**, and press **s** to start or **R** to restart. From another network request `http://HOST/.well-known/backmux-http01`. Expect `Backmux HTTP-01`. A timeout suggests checking DNS, both A and AAAA records, forwarding and ISP blocking. A different response suggests a conflicting proxy or service. A local bind cannot prove public reachability.
4. Inspect Access for certificate names, expiration in UTC, next check and validation errors. Staging certificates are for testing. Select production and restart after testing. Verify the HTTPS URL from the external network, including the nonstandard external port if applicable. Check browser trust before entering credentials. Press **n** on the main panel for manual renewal. The IP slot uses the shortlived profile and starts checking for renewal well before expiration. A failed renewal keeps the installed certificate in memory.
5. For a headless server, register the displayed HTTPS callback ending in `/api/auth/oauth/callback` with your provider. Run `backmux web oauth set --issuer URL --client-id ID --allow-sub SUBJECT` and restart. Open the public URL on the destination desktop and choose **Continue with SSO**. The browser must finish the flow on the same origin. Never send a local operator link to the other device.

Listener and access-field edits share the draft: press **a** to apply them, or **d** to discard them. For manual TLS use both absolute PEM paths in Advanced and renew the files yourself. Clear both to resume the selected certificate mode. For proxy termination use the Proxy fields in Advanced with only the actual proxy addresses authorized. Keep the direct listener and proxy separate.

## Windows sharing

Requires WSL 2 with wslinfo and Windows PowerShell interop, one active Private IPv4 interface with Windows Firewall enabled and a running managed LAN HTTPS listener. Use a fixed port and the guest address or 0.0.0.0. In Access press **w**. Review the interface, subnet scope, service port, firewall defaults and desktop URL. Press Enter to request Windows approval. Esc cancels the preview.

Mirrored networking adds inbound TCP rules scoped to the private address, port and subnet in Windows and Hyper-V. NAT uses a Windows IPv4 port proxy to the current non-loopback guest address. NAT clients share a network peer address and each browser still has to authenticate. NAT restarts the managed service so its LAN certificate includes the desktop address. Trust the LAN CA on the destination device after verifying it independently.

Backmux keeps the endpoint in the store's web directory. Windows records the random rule identifier and forward tuple under HKLM. A managed restart checks that record and may request approval to repair or replace sharing. Press **x** to remove it. Stopping with `backmux web stop` also requests cleanup. A forced termination, unreachable Windows interop or refused cleanup may leave rules present. Retry removal before deleting the store. This helper does not change the network category, default firewall policies or router settings.

## Acceptance check on each Windows mode

- From a second LAN device open the displayed URL. Verify the certificate, sign in, open a terminal and verify WebSocket traffic. Check that a fresh browser needs sign-in.
- Decline approval, then try a conflicting Windows port. Verify the existing listener remains intact. Retry with a free port.
- Restart WSL and the managed service. Verify the new guest address, change the LAN port and restart again. Verify the old forward is gone.
- Remove sharing. Check the managed rules and NAT mapping are gone and unrelated firewall and port proxy entries are unchanged. Existing independent user rules can still permit access.
