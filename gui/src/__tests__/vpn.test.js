import { describe, it, expect, beforeEach } from 'vitest';
import { applyStatus, setHero } from '../vpn.js';
import { state } from '../state.js';
import { SESSION_EXPIRED_MESSAGE } from '../utils.js';

// Mocking the $ function from state.js is tricky because it's exported.
// But vpn.js imports it.
// We can use vi.mock or just define the DOM elements.

describe('applyStatus', () => {
  beforeEach(() => {
    // Reset state
    state.serviceAvailable = false;
    state.running = false;
    state.hero = 'off';
    state.disconnecting = false;
    state.vpnState = 'Stopped';
    state.failureToastError = null;
    state.prefs.active_id = 'test-id';
    state.prefs.connections = [{ id: 'test-id', label: 'Test Node', endpoint: 'test:443' }];

    // Setup DOM
    document.body.innerHTML = `
      <button id="connect-btn"></button>
      <div id="ip-readout"></div>
      <div id="hero-title"></div>
      <div id="hero-subtitle"></div>
      <div id="hero-status"></div>
      <div id="net-endpoint"></div>
      <div id="net-service"></div>
      <div id="net-protocol"></div>
      <div id="net-transport"></div>
      <div id="toast"></div>
    `;
  });

  it('disables button when service is offline', () => {
    applyStatus({ service_available: false });
    expect(state.serviceAvailable).toBe(false);
    expect(document.getElementById('connect-btn').disabled).toBe(true);
    expect(document.getElementById('net-service').textContent).toBe('Offline');
  });

  it('enables button when service is online and stopped', () => {
    applyStatus({ service_available: true, running: false, state: 'Stopped' });
    expect(state.serviceAvailable).toBe(true);
    expect(document.getElementById('connect-btn').disabled).toBe(false);
    expect(document.getElementById('connect-btn').textContent).toBe('Connect');
  });

  it('sets hero to on when connected', () => {
    applyStatus({
      service_available: true,
      running: true,
      state: 'Connected',
      assigned_ip: '10.8.0.2',
    });
    expect(state.hero).toBe('on');
    expect(document.getElementById('connect-btn').textContent).toBe('Disconnect');
    expect(document.getElementById('ip-readout').textContent).toBe('10.8.0.2');
    expect(document.getElementById('hero-status').textContent).toBe('Connected');
    expect(document.getElementById('net-service').textContent).toBe('Running');
  });

  it('hides the tunnel IP while the tunnel is not up', () => {
    applyStatus({
      service_available: true,
      running: false,
      state: 'Starting',
      assigned_ip: '10.8.0.2',
    });
    expect(state.hero).toBe('connecting');
    expect(document.getElementById('ip-readout').textContent).toBe('—');
  });

  it('clears stale tunnel IP when a later status has no assigned IP', () => {
    applyStatus({
      service_available: true,
      running: true,
      state: 'Connected',
      assigned_ip: '10.8.0.2',
    });
    applyStatus({
      service_available: true,
      running: false,
      state: 'Failed',
      last_error: 'Auth failed',
    });
    expect(document.getElementById('ip-readout').textContent).toBe('—');

    applyStatus({
      service_available: true,
      running: true,
      state: 'Connected',
      assigned_ip: '10.8.0.3',
    });
    applyStatus({ service_available: true, running: false, state: 'Stopped' });
    expect(document.getElementById('ip-readout').textContent).toBe('—');

    applyStatus({
      service_available: true,
      running: true,
      state: 'Connected',
      assigned_ip: '10.8.0.4',
    });
    applyStatus({ service_available: false, running: false, state: 'Stopped' });
    expect(document.getElementById('ip-readout').textContent).toBe('—');
  });

  it('keeps existing session start when already connected', () => {
    state.hero = 'on';
    state.sessionStart = 12345;

    applyStatus({ service_available: true, running: true, state: 'Connected' });

    expect(state.sessionStart).toBe(12345);
  });

  it('shows connecting and disconnecting status from backend state', () => {
    applyStatus({ service_available: true, running: false, state: 'Starting' });
    expect(state.hero).toBe('connecting');
    expect(document.getElementById('connect-btn').textContent).toBe('Connecting…');

    state.disconnecting = true;
    applyStatus({ service_available: true, running: false, state: 'Stopping' });
    expect(state.hero).toBe('disconnecting');
    expect(document.getElementById('connect-btn').title).toBe('Disconnecting...');
  });

  it('clears session and shows error on Failed state', () => {
    state.sessionStart = 12345;
    applyStatus({ service_available: true, state: 'Failed', last_error: 'Auth failed' });
    expect(state.hero).toBe('off');
    expect(state.sessionStart).toBeNull();
    expect(document.getElementById('toast').textContent).toBe('Auth failed');
  });

  it('shows the failure toast once while the service stays Failed', () => {
    const toast = document.getElementById('toast');
    const failed = { service_available: true, state: 'Failed', last_error: 'Auth failed' };
    applyStatus(failed);
    expect(toast.textContent).toBe('Auth failed');

    toast.textContent = '';
    applyStatus(failed);
    applyStatus(failed);
    expect(toast.textContent).toBe('');
  });

  it('shows a new failure toast when the error text changes', () => {
    const toast = document.getElementById('toast');
    applyStatus({ service_available: true, state: 'Failed', last_error: 'Auth failed' });
    toast.textContent = '';

    applyStatus({ service_available: true, state: 'Failed', last_error: 'Server unreachable' });
    expect(toast.textContent).toBe('Server unreachable');
  });

  it('shows the failure toast again after leaving and re-entering Failed', () => {
    const toast = document.getElementById('toast');
    const failed = { service_available: true, state: 'Failed', last_error: 'Auth failed' };
    applyStatus(failed);
    applyStatus({ service_available: true, running: false, state: 'Starting' });
    toast.textContent = '';

    applyStatus(failed);
    expect(toast.textContent).toBe('Auth failed');
  });

  it('keeps the friendly session-expired toast when the service reports login required', () => {
    const toast = document.getElementById('toast');
    const failed = {
      service_available: true,
      state: 'Failed',
      last_error: 'KEYCLOAK_LOGIN_REQUIRED: refresh token expired',
    };
    applyStatus(failed);
    expect(toast.textContent).toBe(SESSION_EXPIRED_MESSAGE);

    applyStatus(failed);
    expect(toast.textContent).toBe(SESSION_EXPIRED_MESSAGE);
    expect(toast.textContent).not.toContain('KEYCLOAK_LOGIN_REQUIRED');
  });

  it('treats Reconnecting as connecting with a calm hint, not a hard failure', () => {
    applyStatus({
      service_available: true,
      running: false,
      state: 'Reconnecting',
      last_error: 'H3 recv_response failed: ApplicationClose: H3_NO_ERROR',
    });
    expect(state.hero).toBe('connecting');
    expect(document.getElementById('connect-btn').disabled).toBe(false);
    expect(document.getElementById('connect-btn').textContent).toBe('Disconnect');
    const toast = document.getElementById('toast');
    // Non-error hint, and it must NOT surface the raw H3_NO_ERROR text.
    expect(toast.dataset.kind).toBe('hint');
    expect(toast.textContent.toLowerCase()).toContain('reconnecting');
    expect(toast.textContent).not.toContain('H3_NO_ERROR');
  });

  it('handles missing active connection by disabling connect', () => {
    state.prefs.active_id = 'missing';
    state.prefs.connections = [];

    applyStatus({ service_available: true, running: false, state: 'Stopped' });

    expect(document.getElementById('connect-btn').disabled).toBe(true);
    expect(document.getElementById('connect-btn').title).toBe(
      'Select or add a saved connection first'
    );
    expect(document.getElementById('hero-title').textContent).toBe('No connection selected');
  });

  it('service offline clears disconnecting state', () => {
    state.disconnecting = true;
    state.hero = 'disconnecting';

    applyStatus({ service_available: false, running: false, state: 'Stopping' });

    expect(state.disconnecting).toBe(false);
    expect(state.hero).toBe('off');
    expect(document.getElementById('connect-btn').disabled).toBe(true);
  });

  it('failed state without last_error leaves toast untouched', () => {
    const toast = document.getElementById('toast');
    toast.textContent = '';

    applyStatus({ service_available: true, state: 'Failed' });

    expect(state.lastError).toBeNull();
    expect(toast.textContent).toBe('');
  });

  it('returns early when the connect button is not mounted', () => {
    document.getElementById('connect-btn').remove();

    expect(() => applyStatus({ service_available: true, running: true })).not.toThrow();
    expect(state.running).toBe(true);
  });

  it('setHero returns early when the connect button is not mounted', () => {
    document.getElementById('connect-btn').remove();

    expect(() => setHero('on')).not.toThrow();
    expect(document.documentElement.getAttribute('data-state')).toBe('on');
  });
});
