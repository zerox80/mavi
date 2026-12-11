"""Panel admin usernames are case-insensitive: Keycloak stores them in lowercase."""

from __future__ import annotations

import unittest
from urllib.parse import parse_qs, urlparse

from scripts.server_installer.config import ConfigurationError, validate_username
from scripts.server_installer.keycloak_bootstrap import KeycloakAdmin, KeycloakError, PANEL_ROLES


class FakeKeycloakUsers:
    """In-memory user endpoints with Keycloak's lowercase storage and exact search."""

    def __init__(self, hide_created_users: bool = False) -> None:
        self.users: dict[str, dict] = {}
        self.password_set: set[str] = set()
        self.roles: dict[str, list] = {}
        self.hide_created_users = hide_created_users

    def request(self, method, path, payload=None, **_kwargs):
        parsed = urlparse(path)
        if method == "GET" and parsed.path.endswith("/users"):
            wanted = parse_qs(parsed.query)["username"][0].lower()
            return [dict(user) for name, user in self.users.items() if name == wanted and not self.hide_created_users]
        if method == "POST" and parsed.path.endswith("/users"):
            name = payload["username"].lower()
            if name in self.users:
                raise KeycloakError("Keycloak POST failed: HTTP 409: User exists with same username")
            self.users[name] = {"id": f"id-{name}", "username": name}
            return {}
        if method == "PUT" and parsed.path.endswith("/reset-password"):
            self.password_set.add(parsed.path.split("/")[-2])
            return {}
        if method == "GET" and parsed.path.endswith("/role-mappings/realm"):
            return list(self.roles.get(parsed.path.split("/")[-3], []))
        if method == "POST" and parsed.path.endswith("/role-mappings/realm"):
            self.roles.setdefault(parsed.path.split("/")[-3], []).extend(payload)
            return {}
        raise AssertionError(f"unexpected request: {method} {path}")


class AdminUsernameTests(unittest.TestCase):
    def api(self, keycloak: FakeKeycloakUsers) -> KeycloakAdmin:
        api = KeycloakAdmin("https://auth.example.com", "mavi-vpn", "admin", "not-sent")
        api.ensure_role = lambda name: {"name": name, "id": name}
        api._request = keycloak.request
        return api

    def test_validate_username_lowercases_the_name(self):
        self.assertEqual(validate_username("Admin"), "admin")
        self.assertEqual(validate_username("  Max.Mustermann@Example.COM "), "max.mustermann@example.com")
        self.assertEqual(validate_username("panel-admin"), "panel-admin")

    def test_validate_username_still_rejects_invalid_names(self):
        for value in ("", "   ", "bad name", "admin/../x", "ü", "a" * 129):
            with self.subTest(value=value), self.assertRaises(ConfigurationError):
                validate_username(value)

    def test_mixed_case_admin_is_created_with_password_and_roles(self):
        keycloak = FakeKeycloakUsers()
        result = self.api(keycloak).ensure_admin("Admin", "admin@example.com", lambda: "temp-pass")
        self.assertTrue(result.created)
        self.assertEqual(result.username, "admin")
        self.assertEqual(result.temporary_password, "temp-pass")
        self.assertEqual(keycloak.password_set, {"id-admin"})
        self.assertEqual({role["name"] for role in keycloak.roles["id-admin"]}, set(PANEL_ROLES))

    def test_rerun_with_different_case_finds_the_existing_admin(self):
        keycloak = FakeKeycloakUsers()
        api = self.api(keycloak)
        api.ensure_admin("Admin", "admin@example.com", lambda: "temp-pass")
        for spelling in ("Admin", "admin", "ADMIN"):
            with self.subTest(spelling=spelling):
                result = api.ensure_admin(spelling, "admin@example.com", lambda: "must-not-be-used")
                self.assertFalse(result.created)
                self.assertEqual(result.username, "admin")
                self.assertEqual(result.temporary_password, "")
        self.assertEqual(list(keycloak.users), ["admin"])

    def test_missing_user_after_creation_is_a_keycloak_error(self):
        keycloak = FakeKeycloakUsers(hide_created_users=True)
        with self.assertRaises(KeycloakError) as caught:
            self.api(keycloak).ensure_admin("Admin", "admin@example.com", lambda: "temp-pass")
        self.assertIn("admin", str(caught.exception))
        self.assertEqual(keycloak.password_set, set())


if __name__ == "__main__":
    unittest.main()
