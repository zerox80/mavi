use super::{DaemonState, IpcRequest, IpcResponse, Ordering};

pub(super) fn resolve(
    request: IpcRequest,
    state: &DaemonState,
) -> Result<(IpcRequest, Option<String>), IpcResponse> {
    let (session_id, request) = match request {
        IpcRequest::StartScoped { session_id, config } => {
            if session_id.is_empty() || session_id.len() > 128 {
                return Err(IpcResponse::Error("Invalid session ID".into()));
            }
            return Ok((IpcRequest::Start(config), Some(session_id)));
        }
        IpcRequest::SessionStatus { session_id } => (session_id, IpcRequest::Status),
        IpcRequest::UpdateSessionToken { session_id, token } => {
            (session_id, IpcRequest::UpdateToken { token })
        }
        IpcRequest::StopSession { session_id } => (session_id, IpcRequest::Stop),
        request => return Ok((request, None)),
    };
    if state.session_id.as_deref() != Some(session_id.as_str())
        || !state.vpn_running.load(Ordering::SeqCst)
    {
        return Err(IpcResponse::Error("VPN session is no longer active".into()));
    }
    Ok((request, None))
}

/// Only `StartScoped` yields a session ID. Its GUI keeps the Keycloak refresh
/// token and pushes access tokens via `UpdateSessionToken`, so the daemon waits
/// for pushes instead of refreshing or ending the session on token expiry.
pub(super) fn token_source(session_id: Option<&str>) -> crate::vpn_core::TokenSource {
    if session_id.is_some() {
        crate::vpn_core::TokenSource::Pushed
    } else {
        crate::vpn_core::TokenSource::SelfRefresh
    }
}

#[cfg(test)]
mod tests;
