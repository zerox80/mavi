use crate::commands::VpnStatus;
use crate::ipc::send_ipc_request;
use shared::ipc::{IpcRequest, IpcResponse, VpnState, KEYCLOAK_LOGIN_REQUIRED_PREFIX};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Emitter, Manager, Wry,
};
use tracing::{info, warn};

/// Toggle label and tooltip shown in the tray.
type TrayPresentation = (&'static str, &'static str);

/// Map a polled status to the tray toggle label and tooltip. The label names
/// what the frontend's `toggleConnection` does when the item emits `tray-toggle`.
fn tray_presentation(service_available: bool, state: &VpnState) -> TrayPresentation {
    if !service_available {
        return ("Connect", "Mavi VPN - Service unavailable");
    }
    match state {
        VpnState::Connected => ("Disconnect", "Mavi VPN - Connected"),
        VpnState::Starting => ("Cancel Connection", "Mavi VPN - Connecting"),
        VpnState::Reconnecting => ("Disconnect", "Mavi VPN - Reconnecting"),
        VpnState::Stopping => ("Disconnecting…", "Mavi VPN - Disconnecting"),
        VpnState::Stopped | VpnState::Failed => ("Connect", "Mavi VPN - Disconnected"),
    }
}

/// Tray handles the status poller updates whenever the VPN state changes.
pub(crate) struct TrayStatus {
    icon: TrayIcon<Wry>,
    toggle: MenuItem<Wry>,
}

impl TrayStatus {
    fn show(&self, (label, tooltip): TrayPresentation) {
        if let Err(error) = self.toggle.set_text(label) {
            warn!(error = %error, "Could not update tray menu label");
        }
        if let Err(error) = self.icon.set_tooltip(Some(tooltip)) {
            warn!(error = %error, "Could not update tray tooltip");
        }
    }
}

pub(crate) fn setup_tray(app: &tauri::App) -> Result<TrayStatus, Box<dyn std::error::Error>> {
    let (label, tooltip) = tray_presentation(true, &VpnState::Stopped);
    let show = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", label, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &toggle, &quit])?;

    let icon = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip(tooltip)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            "toggle" => {
                let _ = app.emit("tray-toggle", ());
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .build(app)?;
    Ok(TrayStatus { icon, toggle })
}

pub(crate) fn start_status_poller(app: AppHandle, tray: TrayStatus) {
    tauri::async_runtime::spawn(async move {
        let mut last_kc_login_error: Option<String> = None;
        let mut last_status_signature: Option<String> = None;
        let mut last_tray = tray_presentation(true, &VpnState::Stopped);

        loop {
            let status = match send_ipc_request(&IpcRequest::Status).await {
                Ok(IpcResponse::Status {
                    running,
                    endpoint,
                    state,
                    last_error,
                    assigned_ip,
                }) => VpnStatus {
                    running,
                    endpoint,
                    service_available: true,
                    state,
                    last_error,
                    assigned_ip,
                },
                Ok(IpcResponse::Error(error)) | Err(error) => VpnStatus::service_unavailable(error),
                Ok(_) => VpnStatus::service_unavailable("Unexpected service response".into()),
            };

            let status_signature = format!(
                "{:?}|{}|{:?}|{:?}|{:?}|{}",
                status.state,
                status.running,
                status.endpoint,
                status.assigned_ip,
                status.last_error,
                status.service_available
            );
            if last_status_signature.as_deref() != Some(status_signature.as_str()) {
                if let Some(error) = status.last_error.as_deref() {
                    warn!(
                        state = ?status.state,
                        running = status.running,
                        endpoint = ?status.endpoint,
                        assigned_ip = ?status.assigned_ip,
                        service_available = status.service_available,
                        error = %error,
                        "VPN status changed with error"
                    );
                } else {
                    info!(
                        state = ?status.state,
                        running = status.running,
                        endpoint = ?status.endpoint,
                        assigned_ip = ?status.assigned_ip,
                        service_available = status.service_available,
                        "VPN status changed"
                    );
                }
                last_status_signature = Some(status_signature);
            }

            let presentation = tray_presentation(status.service_available, &status.state);
            if presentation != last_tray {
                tray.show(presentation);
                last_tray = presentation;
            }

            let kc_login_error = status
                .last_error
                .as_deref()
                .and_then(|error| error.strip_prefix(KEYCLOAK_LOGIN_REQUIRED_PREFIX))
                .map(str::trim)
                .filter(|message| !message.is_empty())
                .map(str::to_string);

            if kc_login_error != last_kc_login_error {
                if let Some(message) = kc_login_error.as_deref() {
                    let _ = app.emit("kc-needs-login", message.to_string());
                }
                last_kc_login_error = kc_login_error;
            }

            let _ = app.emit("vpn-status-update", &status);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::tray_presentation;
    use shared::ipc::VpnState;

    #[test]
    fn connected_tray_offers_disconnect() {
        assert_eq!(
            tray_presentation(true, &VpnState::Connected),
            ("Disconnect", "Mavi VPN - Connected")
        );
    }

    #[test]
    fn stopped_or_failed_tray_offers_connect() {
        for state in [VpnState::Stopped, VpnState::Failed] {
            assert_eq!(
                tray_presentation(true, &state),
                ("Connect", "Mavi VPN - Disconnected")
            );
        }
    }

    #[test]
    fn transitional_states_match_the_toggle_action() {
        assert_eq!(
            tray_presentation(true, &VpnState::Starting),
            ("Cancel Connection", "Mavi VPN - Connecting")
        );
        assert_eq!(
            tray_presentation(true, &VpnState::Reconnecting),
            ("Disconnect", "Mavi VPN - Reconnecting")
        );
        assert_eq!(
            tray_presentation(true, &VpnState::Stopping),
            ("Disconnecting…", "Mavi VPN - Disconnecting")
        );
    }

    #[test]
    fn unavailable_service_is_not_reported_as_connected() {
        for state in [VpnState::Connected, VpnState::Stopped] {
            assert_eq!(
                tray_presentation(false, &state),
                ("Connect", "Mavi VPN - Service unavailable")
            );
        }
    }
}
