export function escapeHtml(s) {
  return String(s).replace(
    /[&<>"']/g,
    (ch) =>
      ({
        '&': '&amp;',
        '<': '&lt;',
        '>': '&gt;',
        '"': '&quot;',
        "'": '&#39;',
      })[ch]
  );
}

// Prefix the service puts on last_error when the Keycloak session cannot be renewed.
const KEYCLOAK_LOGIN_REQUIRED_PREFIX = 'KEYCLOAK_LOGIN_REQUIRED:';
export const SESSION_EXPIRED_MESSAGE = 'Your session expired — click Connect to log in again.';

export function friendlyError(e) {
  const s = String(e);
  if (s.startsWith(KEYCLOAK_LOGIN_REQUIRED_PREFIX)) return SESSION_EXPIRED_MESSAGE;
  if (
    s.includes('10061') ||
    s.includes('connection refused') ||
    s.includes('Verbindung verweigert')
  )
    return 'VPN daemon is not running.';
  if (s.includes('10060') || s.includes('timed out'))
    return 'Connection timed out. Check endpoint and firewall.';
  if (s.includes('cert') || s.includes('certificate'))
    return 'Certificate error. Verify the certificate PIN.';
  return s;
}

export function heroFromVpnStatus(status = {}, currentHero = 'off', disconnecting = false) {
  const serviceAvailable = !!status.service_available;
  const running = !!status.running;
  const vpnState = status.state || (running ? 'Connected' : 'Stopped');

  if (!serviceAvailable || vpnState === 'Failed' || vpnState === 'Stopped') return 'off';
  if (disconnecting || vpnState === 'Stopping') return 'disconnecting';
  if (running || vpnState === 'Connected') return 'on';
  // Reconnecting is a transient auto-retry (e.g. after the server closed an
  // expired-token session); keep the hero on "connecting", never "off".
  if (vpnState === 'Starting' || vpnState === 'Reconnecting') return 'connecting';
  return currentHero === 'disconnecting' ? 'disconnecting' : 'off';
}

export function toConfig(conn) {
  const kcAuth = !!conn.kc_auth;
  return {
    endpoint: conn.endpoint,
    token: kcAuth ? '' : (conn.token ?? ''),
    cert_pin: conn.cert_pin,
    censorship_resistant: !!conn.censorship_resistant,
    http3_framing: !!conn.http3_framing,
    http2_framing: !!conn.http2_framing,
    kc_auth: kcAuth || null,
    kc_url: kcAuth ? (conn.kc_url ?? null) : null,
    kc_realm: kcAuth ? (conn.kc_realm ?? null) : null,
    kc_client_id: kcAuth ? (conn.kc_client_id ?? null) : null,
    ech_config: conn.ech_config ?? null,
    vpn_mtu: conn.vpn_mtu ?? null,
  };
}

export function parseOptionalMtu(value) {
  const text = String(value ?? '').trim();
  if (!text) return { valid: true, value: null };

  const mtu = Number(text);
  const valid = Number.isInteger(mtu) && mtu >= 1280 && mtu <= 1360;
  return { valid, value: valid ? mtu : null };
}
