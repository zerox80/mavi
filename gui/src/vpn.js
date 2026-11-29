import { state, $ } from './state.js';
import { invoke } from './api.js';
import { showToast, hideToast, showServiceOfflineHint, daemonHintText } from './toast.js';
import { updateConnectionListState } from './connections.js';
import { heroFromVpnStatus, toConfig, friendlyError } from './utils.js';
import { selectedConnection, rememberSession, displayedConnection } from './session.js';
import { updateServiceSetup } from './service-setup.js';

export function wireHero() {
  $('connect-btn').addEventListener('click', () => toggleConnection());
}

export function activeConn() {
  return selectedConnection();
}

export async function toggleConnection() {
  if (state.disconnectPending || state.hero === 'disconnecting') return;
  if (
    state.hero === 'connecting' ||
    state.vpnState === 'Starting' ||
    state.vpnState === 'Reconnecting'
  ) {
    return disconnect();
  }
  if (state.hero === 'on') return disconnect();
  return connect();
}

export async function connect() {
  if (state.pendingConnect || state.disconnectPending) return;
  const conn = activeConn();
  if (!conn) {
    showToast('Select a saved connection first, or add one.', 'error');
    return;
  }

  const config = toConfig(conn);
  if (!config.token && !config.kc_auth) {
    showToast('Edit the saved connection and enter a pre-shared key, or enable Keycloak.', 'error');
    return;
  }

  state.disconnecting = false;
  state.connectAttempt += 1;
  const attempt = state.connectAttempt;
  const requestId = Array.from(crypto.getRandomValues(new Uint8Array(16)),
    byte => byte.toString(16).padStart(2, '0')).join('');
  state.connectRequestId = requestId;
  state.pendingConnect = true;
  state.vpnState = 'Starting';
  rememberSession(conn);
  setHero('connecting');
  try {
    await invoke('save_config', { config });
    if (isStaleConnectAttempt(attempt)) return;
    // connectionId scopes the Keycloak refresh token in the OS keyring.
    // Manual connects reuse a stored refresh token when available, so the user
    // does not have to log in every time. The backend only falls back to a
    // browser login when there is no refresh token or it has been rejected.
    await invoke('vpn_connect', { config, connectionId: conn.id, requestId, forceLogin: false });
    if (isStaleConnectAttempt(attempt)) return;
    // The service cleared its last error for this session, so a new failure
    // gets its own toast even if the error text repeats the previous one.
    state.failureToastError = null;
    state.pendingConnect = false;
    // Immediately fetch the real status instead of waiting up to 2s for
    // the next poller tick. This prevents the UI from showing "Connecting..."
    // when the service has already transitioned to Connected (or Failed).
    await refreshStatus();
  } catch (e) {
    if (isStaleConnectAttempt(attempt)) return;
    state.pendingConnect = false;
    state.connectRequestId = null;
    showToast(friendlyError(e), 'error');
    setHero('off');
  } finally {
    if (state.connectAttempt === attempt) state.pendingConnect = false;
  }
}

export async function disconnect() {
  if (state.disconnectPending) return;
  const requestId = state.connectRequestId;
  state.connectAttempt += 1;
  state.pendingConnect = false;
  state.disconnectPending = true;
  state.disconnecting = true;
  state.sessionStart = null;
  setHero('disconnecting');
  try {
    if (requestId) await invoke('vpn_disconnect', { requestId });
    else await invoke('vpn_disconnect');
    state.connectRequestId = null;
    await waitForStopped();
  } catch (e) {
    state.disconnecting = false;
    showToast(friendlyError(e), 'error');
  } finally {
    state.disconnectPending = false;
    await refreshStatus();
  }
}

function isStaleConnectAttempt(attempt) {
  return state.connectAttempt !== attempt || state.disconnecting;
}

async function waitForStopped() {
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    const status = await invoke('vpn_status');
    applyStatus(status);
    if (!status.service_available || status.state === 'Stopped' || status.state === 'Failed') {
      return;
    }
    await new Promise((r) => setTimeout(r, 250));
  }
}

export async function refreshStatus() {
  try {
    const s = await invoke('vpn_status');
    applyStatus(s);
  } catch (error) {
    applyStatus({ running: false, endpoint: null, service_available: false, last_error: String(error) });
  }
}

export function applyStatus(status) {
  updateServiceSetup(status);
  state.serviceAvailable = !!status.service_available;
  state.running = !!status.running;
  state.activeEndpoint = status.endpoint || null;
  state.vpnState = status.state || (state.running ? 'Connected' : 'Stopped');
  state.lastError = status.last_error || null;
  // Leaving Failed re-arms the failure toast for the next failure.
  if (state.vpnState !== 'Failed') state.failureToastError = null;
  if (!state.pendingConnect && state.sessionConnection &&
      state.activeEndpoint && state.sessionConnection.endpoint !== state.activeEndpoint) {
    state.sessionConnection = null;
  }

  const btn = $('connect-btn');
  if (!btn) return;

  setText('ip-readout', status.assigned_ip || '—');

  if (!state.serviceAvailable && !state.pendingConnect && !state.disconnectPending) {
    state.disconnecting = false;
    setHero('off');
    btn.disabled = true;
    btn.title = daemonHintText(state.lastError);
    showServiceOfflineHint(state.lastError);
    updateNetworkPanel();
    return;
  }

  const nextHero = state.disconnectPending ? 'disconnecting'
    : state.pendingConnect ? 'connecting'
      : heroFromVpnStatus(status, state.hero, state.disconnecting);

  if (state.vpnState === 'Failed' && !state.pendingConnect && !state.disconnectPending) {
    state.disconnecting = false;
    setHero('off');
    state.sessionStart = null;
    btn.disabled = !activeConn();
    btn.title = activeConn() ? '' : 'Select or add a saved connection first';
    // vpn-status-update repeats every 2 s: toast once per failure or new error
    // text, so a friendlier toast shown meanwhile is not overwritten.
    if (state.lastError && state.lastError !== state.failureToastError) {
      state.failureToastError = state.lastError;
      showToast(friendlyError(state.lastError), 'error');
    }
  } else if (nextHero === 'on') {
    state.disconnecting = false;
    // First transition into 'on' stamps sessionStart
    if (state.hero !== 'on') state.sessionStart = Date.now();
    setHero('on');
    btn.disabled = false;
    btn.title = '';
    hideToast('hint');
  } else if (nextHero === 'disconnecting') {
    setHero('disconnecting');
    btn.disabled = true;
    btn.title = 'Disconnecting...';
    hideToast('hint');
  } else if (nextHero === 'connecting') {
    setHero('connecting');
    if (state.vpnState === 'Starting') {
      btn.textContent = 'Connecting…';
    }
    // A mid-session drop that is being auto-retried: show a calm, non-error
    // hint instead of the old red failure toast. First-time connects (Starting)
    // stay silent — the status pill already reads "Connecting".
    if (state.vpnState === 'Reconnecting') {
      btn.disabled = false;
      btn.title = 'Disconnect';
      showToast('Connection dropped — reconnecting…', 'hint', 0);
    } else {
      btn.disabled = false;
      btn.title = 'Cancel connection attempt';
      hideToast('hint');
    }
  } else {
    state.disconnecting = false;
    setHero('off');
    state.sessionStart = null;
    btn.disabled = !activeConn();
    btn.title = activeConn() ? '' : 'Select or add a saved connection first';
    hideToast('hint');
  }
  updateNetworkPanel();
}

export function setHero(s) {
  state.hero = s;
  if (s === 'off') state.sessionConnection = null;
  document.documentElement.setAttribute('data-state', s);

  const btn = $('connect-btn');
  if (!btn) return;

  btn.textContent =
    s === 'on'
      ? 'Disconnect'
      : s === 'connecting'
        ? state.vpnState === 'Reconnecting'
          ? 'Disconnect'
          : 'Cancel'
        : s === 'disconnecting'
          ? 'Disconnecting…'
          : 'Connect';
  if (s === 'connecting' || s === 'disconnecting') {
    btn.disabled = s === 'disconnecting';
  }

  const labels = {
    off: 'Not connected',
    connecting: 'Connecting',
    disconnecting: 'Disconnecting',
    on: 'Connected',
  };
  setText('hero-status', labels[s]);
  // The tunnel address is only meaningful while the tunnel is up.
  if (s !== 'on') setText('ip-readout', '—');

  applyHeroForSelection();
  updateConnectionListState();
}

export function applyHeroForSelection() {
  const conn = displayedConnection();
  if (conn) {
    setText('hero-title', conn.label);
    setText(
      'hero-subtitle',
      state.hero === 'on'
        ? 'Traffic is routed through this connection'
        : state.hero === 'connecting'
          ? 'Establishing a secure connection…'
          : state.hero === 'disconnecting'
            ? 'Closing the connection and restoring routes'
            : 'Ready to connect'
    );
  } else {
    setText('hero-title', 'No connection selected');
    setText('hero-subtitle', 'Add a connection to get started');
  }
  const btn = $('connect-btn');
  if (btn) {
    btn.disabled =
      state.hero === 'disconnecting' ||
      (!state.running && !state.serviceAvailable && !state.pendingConnect) ||
      (state.hero === 'off' && !conn);
  }
  updateNetworkPanel();
}

export function updateNetworkPanel() {
  const conn = displayedConnection();
  setText('net-endpoint', conn?.endpoint || '—');
  const denied = state.lastError?.toLowerCase().includes('permission denied');
  setText('net-service', state.serviceAvailable ? 'Running' : denied ? 'Access denied' : 'Offline');
  if (conn?.transportUnknown) {
    setText('net-protocol', '—');
    setText('net-transport', '—');
  } else if (conn?.http2_framing) {
    setText('net-protocol', 'TCP · TLS 1.3');
    setText('net-transport', 'HTTP/2 CONNECT-IP');
  } else {
    setText('net-protocol', 'QUIC · TLS 1.3');
    setText(
      'net-transport',
      conn?.http3_framing || conn?.censorship_resistant ? 'HTTP/3' : 'Raw QUIC'
    );
  }
}

function setText(id, text) {
  const el = $(id);
  if (el) el.textContent = text;
}
