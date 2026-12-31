"""The clients need Keycloak's `basic` scope, which supplies the `sub` claim."""
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from scripts.server_installer.keycloak_bootstrap import KeycloakAdmin, bootstrap_panel

REALM = "/admin/realms/mavi-vpn"


class FakeKeycloak:
    def __init__(self, scopes=("email", "basic"), clients=("mavi-panel", "mavi-client"), assigned=("email",)):
        self.scopes = scopes
        self.clients = clients
        self.assigned = {f"id-{client}": set(assigned) for client in clients}
        self.updates = []

    def request(self, method, path, payload=None, **_kwargs):
        if method == "GET" and path == f"{REALM}/client-scopes":
            return [{"id": f"id-{name}", "name": name} for name in self.scopes]
        if method == "GET" and path.startswith(f"{REALM}/clients?clientId="):
            wanted = path.split("=", 1)[1]
            return [{"id": f"id-{name}", "clientId": name} for name in self.clients if name == wanted]
        client, _, scope = path.removeprefix(f"{REALM}/clients/").partition("/default-client-scopes")
        if method == "GET":
            return [{"name": name} for name in self.assigned[client]]
        if method == "PUT":
            self.updates.append((client, scope))
            self.assigned[client].add(scope.removeprefix("/id-"))
            return {}
        raise AssertionError(f"Unexpected request: {method} {path}")


class BasicScopeTests(unittest.TestCase):
    def api(self, keycloak):
        api = KeycloakAdmin("https://auth.example.com", "mavi-vpn", "admin", "not-sent")
        api._request = keycloak.request
        return api

    def test_new_panel_client_is_created_with_the_scope(self):
        client = self.api(FakeKeycloak())._client_representation("https://panel.example.com", "secret")
        self.assertIn("basic", client["defaultClientScopes"])

    def test_missing_scope_is_added_once_to_an_existing_client(self):
        keycloak = FakeKeycloak()
        api = self.api(keycloak)
        api.ensure_basic_scope("mavi-client")
        api.ensure_basic_scope("mavi-client")
        self.assertEqual(keycloak.updates, [("id-mavi-client", "/id-basic")])
        self.assertEqual(keycloak.assigned["id-mavi-client"], {"email", "basic"})

    def test_old_keycloak_without_the_scope_is_left_unchanged(self):
        keycloak = FakeKeycloak(scopes=("email",))
        self.api(keycloak).ensure_basic_scope("mavi-client")
        self.assertEqual(keycloak.updates, [])

    def test_unknown_client_does_not_stop_the_bootstrap(self):
        keycloak = FakeKeycloak(clients=("mavi-panel",))
        self.api(keycloak).ensure_basic_scope("mavi-client")
        self.assertEqual(keycloak.updates, [])

    def test_bootstrap_repairs_the_panel_and_the_configured_vpn_client(self):
        for configured, expected in (({}, "mavi-client"), ({"VPN_KEYCLOAK_CLIENT_ID": "custom"}, "custom")):
            with self.subTest(expected=expected), tempfile.TemporaryDirectory() as directory:
                values = {"DOMAIN_NAME": "example.com", "KEYCLOAK_ADMIN_PASS": "x", "MAVI_PANEL_CLIENT_SECRET": "s", **configured}
                with mock.patch("scripts.server_installer.keycloak_bootstrap.KeycloakAdmin") as admin_class:
                    admin = admin_class.return_value
                    admin.ensure_client.return_value = ("client-id", "s")
                    bootstrap_panel(values, Path(directory) / ".env")
                self.assertEqual(admin.ensure_basic_scope.call_args_list, [mock.call("mavi-panel"), mock.call(expected)])


if __name__ == "__main__":
    unittest.main()
