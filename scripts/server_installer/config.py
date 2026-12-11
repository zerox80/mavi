"""Configuration planning and atomic .env updates for the server installer."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timezone
import os
from pathlib import Path
import re
import secrets
import shlex
import tempfile
from typing import Callable, Mapping

CLASSIC = "classic"
KEYCLOAK = "keycloak"
PANEL = "panel"
MODES = (PANEL, CLASSIC, KEYCLOAK)
PROXY_NGINX = "nginx"
PROXY_TRAEFIK = "traefik"
PROXY_EXTERNAL = "external"
PROXY_MODES = (PROXY_NGINX, PROXY_EXTERNAL, PROXY_TRAEFIK)
BASE_COMPOSE = "docker-compose.yml"
KEYCLOAK_COMPOSE = "keycloak/docker-compose.yml"
PANEL_COMPOSE = "panel/docker-compose.yml"
_SECRET_KEYS = (
    "VPN_AUTH_TOKEN",
    "KEYCLOAK_DB_PASSWORD",
    "KEYCLOAK_ADMIN_PASS",
    "MAVI_PANEL_DB_PASSWORD",
    "MAVI_PANEL_CLIENT_SECRET",
    "MAVI_PANEL_PROXY_TOKEN",
)
# Values owned by the setup questions. Custom network settings and credentials
# remain in place when the user explicitly starts those questions again.
RECONFIGURE_KEYS = frozenset({
    "DOMAIN_NAME", "ACME_EMAIL", "MAVI_PROXY_MODE", "VPN_KEYCLOAK_URL",
    "MAVI_PANEL_VPN_ENDPOINT", "MAVI_PANEL_TRANSPORT", "COMPOSE_FILE", "COMPOSE_PROFILES",
    "TRAEFIK_BIND_ADDR", "TRAEFIK_HTTP_PORT", "TRAEFIK_HTTPS_PORT",
    "TRAEFIK_ROUTER_ENTRYPOINTS", "TRAEFIK_TLS_ENABLED", "TRAEFIK_ACME_RESOLVER",
    "TRAEFIK_FORWARDED_HEADERS_INSECURE",
    "MAVI_BUILD_FROM_SOURCE",
})
_ENV_LINE = re.compile(r"^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=")
_SAFE_VALUE = re.compile(r"^[A-Za-z0-9_./:@%+,=-]*$")


class ConfigurationError(ValueError):
    """The requested installation cannot produce a valid configuration."""


@dataclass(frozen=True)
class InstallPlan:
    mode: str
    domain: str = ""
    acme_email: str = ""
    proxy: str = PROXY_NGINX
    create_admin: bool = False
    admin_username: str = "panel-admin"
    admin_email: str = ""
    existing: bool = False
    reconfigure: bool = False
    build_from_source: bool = False

    @property
    def uses_keycloak(self) -> bool:
        return self.mode in (KEYCLOAK, PANEL)

    @property
    def uses_panel(self) -> bool:
        return self.mode == PANEL


@dataclass(frozen=True)
class SaveResult:
    changed: bool
    backup: Path | None = None


def parse_bool(value: str | None) -> bool:
    return (value or "").strip().lower() in {"1", "true", "yes", "on"}


def mode_from_environment(values: Mapping[str, str]) -> str:
    """The panel always implies Keycloak, even in an inconsistent old .env."""
    compose_file = values.get("COMPOSE_FILE", "")
    panel = parse_bool(values.get("MAVI_WEB_PANEL_ENABLED")) or PANEL_COMPOSE in compose_file
    keycloak = parse_bool(values.get("VPN_KEYCLOAK_ENABLED")) or KEYCLOAK_COMPOSE in compose_file
    if panel:
        return PANEL
    if keycloak:
        return KEYCLOAK
    return CLASSIC


def compose_file_for_mode(mode: str, build_from_source: bool = False) -> str:
    if build_from_source:
        files = compose_file_for_mode(mode) + ":docker-compose.build.yml"
        return files + ":panel/docker-compose.build.yml" if mode == PANEL else files
    if mode == PANEL:
        return f"{BASE_COMPOSE}:{KEYCLOAK_COMPOSE}:{PANEL_COMPOSE}"
    if mode == KEYCLOAK:
        return f"{BASE_COMPOSE}:{KEYCLOAK_COMPOSE}"
    if mode == CLASSIC:
        return BASE_COMPOSE
    raise ConfigurationError(f"Unknown installation mode: {mode}")


def validate_domain(domain: str) -> str:
    domain = domain.strip().rstrip(".").lower()
    label = r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?"
    if not re.fullmatch(rf"{label}(?:\.{label})+", domain):
        raise ConfigurationError("Enter a fully qualified DNS name such as example.com.")
    if len(domain) > 253:
        raise ConfigurationError("The domain name is longer than 253 characters.")
    return domain


def validate_username(value: str) -> str:
    value = value.strip()
    if not re.fullmatch(r"[A-Za-z0-9._@-]{1,128}", value):
        raise ConfigurationError("The admin username may contain letters, digits, '.', '_', '@', and '-'.")
    # Keycloak stores and returns usernames in lowercase, so use that form
    # everywhere the installer refers to the account.
    return value.lower()


def generate_secret(_name: str = "") -> str:
    return secrets.token_urlsafe(36)


def proxy_from_environment(values: Mapping[str, str]) -> str:
    """Read the saved proxy mode or infer it for older installations."""
    saved = values.get("MAVI_PROXY_MODE", "").strip()
    if saved:
        if saved not in PROXY_MODES:
            raise ConfigurationError("MAVI_PROXY_MODE must be nginx, external, or traefik.")
        return saved
    bind = values.get("TRAEFIK_BIND_ADDR", "").strip()
    if bind == "0.0.0.0":
        return PROXY_TRAEFIK
    if bind:
        return PROXY_EXTERNAL
    if uses_traefik_profile(values):
        # Older Compose files defaulted to a loopback bind and an external proxy.
        return PROXY_EXTERNAL
    return PROXY_NGINX if values.get("ACME_EMAIL", "").strip() else PROXY_EXTERNAL


def uses_traefik_profile(values: Mapping[str, str]) -> bool:
    return "traefik" in {profile.strip() for profile in values.get("COMPOSE_PROFILES", "").split(",")}


def plan_from_existing(values: Mapping[str, str]) -> InstallPlan:
    mode = mode_from_environment(values)
    return InstallPlan(
        mode=mode,
        domain=values.get("DOMAIN_NAME", ""),
        acme_email=values.get("ACME_EMAIL", ""),
        proxy=proxy_from_environment(values),
        existing=True,
        build_from_source=(parse_bool(values["MAVI_BUILD_FROM_SOURCE"]) if "MAVI_BUILD_FROM_SOURCE" in values
                           else "docker-compose.build.yml" in values.get("COMPOSE_FILE", "").split(":")),
    )


def _secret(values: dict[str, str], key: str, factory: Callable[[str], str], generated: set[str]) -> None:
    if not values.get(key):
        values[key] = factory(key)
        generated.add(key)


def panel_vpn_endpoint(values: Mapping[str, str]) -> str:
    """Preview the same automatic endpoint that the panel resolves at startup."""
    if values.get("MAVI_PANEL_VPN_ENDPOINT"):
        return values["MAVI_PANEL_VPN_ENDPOINT"]
    host = values.get("VPN_PUBLIC_HOST") or values.get("DOMAIN_NAME", "")
    if ":" in host and not host.startswith("["):
        host = f"[{host}]"
    key = "VPN_HTTP2_BIND_ADDR" if values.get("MAVI_PANEL_TRANSPORT") == "http2" else "VPN_BIND_ADDR"
    bind = values.get(key, "")
    port = bind.rsplit(":", 1)[-1] if bind else values.get("VPN_PORT", "10443")
    return f"{host}:{port}"


def build_configuration(
    plan: InstallPlan,
    existing: Mapping[str, str] | None = None,
    secret_factory: Callable[[str], str] = generate_secret,
) -> tuple[dict[str, str], set[str]]:
    """Merge a plan into existing values without replacing existing secrets."""
    values = dict(existing or {})
    if plan.reconfigure:
        profiles = [profile.strip() for profile in values.get("COMPOSE_PROFILES", "").split(",")
                    if profile.strip() and profile.strip() != "traefik"]
        if plan.uses_keycloak and plan.proxy == PROXY_TRAEFIK:
            profiles.append("traefik")
        for key in RECONFIGURE_KEYS:
            values.pop(key, None)
        values["COMPOSE_PROFILES"] = ",".join(profiles)
        # Panel mode needs its role default when the old Keycloak mode had none.
        # Never clear a nonempty existing restriction when changing modes.
        if plan.uses_panel and not values.get("VPN_KEYCLOAK_REQUIRED_ROLE"):
            values.pop("VPN_KEYCLOAK_REQUIRED_ROLE", None)
    generated: set[str] = set()
    if plan.mode not in MODES:
        raise ConfigurationError(f"Unknown installation mode: {plan.mode}")

    values.update(
        {
            "RUST_LOG": values.get("RUST_LOG", "info"),
            "VPN_PORT": values.get("VPN_PORT", "10443"),
            "VPN_MTU": "1280",
            "VPN_NETWORK": values.get("VPN_NETWORK", "10.8.0.0/24"),
            "VPN_NETWORK_V6": values.get("VPN_NETWORK_V6", "fd00::/64"),
            "VPN_DNS": values.get("VPN_DNS", "1.1.1.1"),
            "VPN_CENSORSHIP_RESISTANT": values.get("VPN_CENSORSHIP_RESISTANT", "true"),
            "VPN_MSS_CLAMPING": values.get("VPN_MSS_CLAMPING", "true"),
            "MAVI_WEB_PANEL_ENABLED": "true" if plan.uses_panel else "false",
            "VPN_KEYCLOAK_ENABLED": "true" if plan.uses_keycloak else "false",
            "COMPOSE_FILE": compose_file_for_mode(plan.mode, plan.build_from_source),
            "MAVI_BUILD_FROM_SOURCE": "true" if plan.build_from_source else "false",
            "COMPOSE_PROFILES": values.get(
                "COMPOSE_PROFILES",
                "traefik" if plan.proxy == PROXY_TRAEFIK and plan.uses_keycloak else "",
            ),
        }
    )

    if plan.mode == CLASSIC:
        _secret(values, "VPN_AUTH_TOKEN", secret_factory, generated)
        return values, generated

    domain = validate_domain(plan.domain or values.get("DOMAIN_NAME", ""))
    values["DOMAIN_NAME"] = domain
    values["MAVI_PROXY_MODE"] = plan.proxy
    values["VPN_KEYCLOAK_URL"] = values.get("VPN_KEYCLOAK_URL") or f"https://auth.{domain}"
    values["VPN_KEYCLOAK_REALM"] = values.get("VPN_KEYCLOAK_REALM", "mavi-vpn")
    values["VPN_KEYCLOAK_CLIENT_ID"] = values.get("VPN_KEYCLOAK_CLIENT_ID", "mavi-client")
    values["VPN_KEYCLOAK_REQUIRED_ROLE"] = values.get(
        "VPN_KEYCLOAK_REQUIRED_ROLE", "vpn-user" if plan.uses_panel else ""
    )
    values["KEYCLOAK_ADMIN_USER"] = values.get("KEYCLOAK_ADMIN_USER", "admin")
    _secret(values, "KEYCLOAK_DB_PASSWORD", secret_factory, generated)
    _secret(values, "KEYCLOAK_ADMIN_PASS", secret_factory, generated)

    if plan.uses_panel:
        _secret(values, "MAVI_PANEL_DB_PASSWORD", secret_factory, generated)
        _secret(values, "MAVI_PANEL_PROXY_TOKEN", secret_factory, generated)
        http2_bind = values.get("VPN_HTTP2_BIND_ADDR")
        quic_transport = "http3_censorship_resistant" if parse_bool(values.get("VPN_CENSORSHIP_RESISTANT")) else "quic"
        transport = values.get("MAVI_PANEL_TRANSPORT") or ("http2" if http2_bind else quic_transport)
        values["MAVI_PANEL_TRANSPORT"] = transport

    if not plan.existing or plan.reconfigure:
        values["ACME_EMAIL"] = plan.acme_email or values.get("ACME_EMAIL", "")
        if plan.proxy == PROXY_TRAEFIK:
            values.update(
                {
                    "TRAEFIK_BIND_ADDR": "0.0.0.0",
                    "TRAEFIK_HTTP_PORT": values.get("TRAEFIK_HTTP_PORT", "80"),
                    "TRAEFIK_HTTPS_PORT": values.get("TRAEFIK_HTTPS_PORT", "443"),
                    "TRAEFIK_ROUTER_ENTRYPOINTS": "websecure",
                    "TRAEFIK_TLS_ENABLED": "true",
                    "TRAEFIK_ACME_RESOLVER": "myresolver",
                    "TRAEFIK_FORWARDED_HEADERS_INSECURE": "false",
                }
            )
        # Nginx and external-proxy modes need no Traefik settings: Keycloak and
        # the panel publish loopback ports that the reverse proxy forwards to.
    return values, generated


def parse_env(text: str) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in text.splitlines():
        match = _ENV_LINE.match(line)
        if not match:
            continue
        raw = line[line.index("=", match.start()) + 1 :].strip()
        if not raw:
            values[match.group(1)] = ""
            continue
        lexer = shlex.shlex(raw, posix=True)
        lexer.whitespace_split = True
        lexer.commenters = "#"
        try:
            values[match.group(1)] = " ".join(lexer)
        except ValueError as exc:
            raise ConfigurationError(f"Invalid value for {match.group(1)} in .env: {exc}") from exc
    return values


def load_env(path: Path) -> dict[str, str]:
    if not path.exists():
        return {}
    return parse_env(path.read_text(encoding="utf-8"))


def _encode_value(value: str) -> str:
    if "\n" in value or "\r" in value or "\x00" in value:
        raise ConfigurationError("Environment values cannot contain newlines or null bytes.")
    if _SAFE_VALUE.fullmatch(value):
        return value
    escaped = value.replace("\\", "\\\\").replace('"', '\\"').replace("$", "\\$")
    return f'"{escaped}"'


def update_env_text(original: str, desired: Mapping[str, str]) -> str:
    """Preserve unchanged lines and comments, replacing only effective changes."""
    current = parse_env(original) if original else {}
    updates = {key: value for key, value in desired.items() if current.get(key) != value}
    if original and not updates:
        return original
    lines = original.splitlines(keepends=True)
    replaced: set[str] = set()
    output: list[str] = []
    for line in lines:
        match = _ENV_LINE.match(line)
        key = match.group(1) if match else ""
        if key in updates:
            if key not in replaced:
                ending = "\r\n" if line.endswith("\r\n") else "\n"
                output.append(f"{key}={_encode_value(updates[key])}{ending}")
                replaced.add(key)
            continue
        output.append(line)
    missing = [key for key in desired if key not in current and key not in replaced]
    if missing:
        if output and not output[-1].endswith(("\n", "\r")):
            output[-1] += "\n"
        if output and output[-1].strip():
            output.append("\n")
        output.append("# Server installer settings\n")
        output.extend(f"{key}={_encode_value(desired[key])}\n" for key in missing)
    return "".join(output)


def _write_private(path: Path, content: bytes, exclusive: bool = False) -> None:
    flags = os.O_WRONLY | os.O_CREAT
    flags |= os.O_EXCL if exclusive else os.O_TRUNC
    descriptor = os.open(path, flags, 0o600)
    try:
        if hasattr(os, "fchmod"):
            os.fchmod(descriptor, 0o600)
        with os.fdopen(descriptor, "wb", closefd=False) as stream:
            stream.write(content)
            stream.flush()
            os.fsync(stream.fileno())
    finally:
        os.close(descriptor)


def save_env(path: Path, desired: Mapping[str, str], *, remove_keys: frozenset[str] = frozenset()) -> SaveResult:
    original_bytes = path.read_bytes() if path.exists() else b""
    original = original_bytes.decode("utf-8") if original_bytes else ""
    # Delete only explicitly reset wizard keys that the new mode no longer uses.
    # Keep the untouched original for the backup, including comments/custom keys.
    source = "".join(line for line in original.splitlines(keepends=True)
                     if not ((match := _ENV_LINE.match(line))
                             and match.group(1) in remove_keys and match.group(1) not in desired))
    rendered = update_env_text(source, desired)
    if original_bytes and rendered.encode("utf-8") == original_bytes:
        return SaveResult(False)
    path.parent.mkdir(parents=True, exist_ok=True)
    backup = None
    if original_bytes:
        data = path.parent / "data"
        if not data.exists():
            data.mkdir(mode=0o755)
            os.chmod(data, 0o755)
        backup_dir = data / "env-backups"
        if not backup_dir.exists():
            backup_dir.mkdir(mode=0o700)
            os.chmod(backup_dir, 0o700)
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S")
        backup = backup_dir / f".env-{stamp}-{os.getpid()}"
        _write_private(backup, original_bytes, exclusive=True)
    descriptor, temporary_name = tempfile.mkstemp(prefix=".env.tmp-", dir=path.parent)
    temporary = Path(temporary_name)
    try:
        if hasattr(os, "fchmod"):
            os.fchmod(descriptor, 0o600)
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(rendered.encode("utf-8"))
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
        if hasattr(os, "chmod"):
            os.chmod(path, 0o600)
    except Exception:
        temporary.unlink(missing_ok=True)
        raise
    return SaveResult(True, backup)


def redacted_summary(values: Mapping[str, str]) -> dict[str, str]:
    return {key: ("<redacted>" if key in _SECRET_KEYS and value else value) for key, value in values.items()}
