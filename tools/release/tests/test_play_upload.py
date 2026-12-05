"""The Play upload: the requests it sends, and that no secret is printed."""

from __future__ import annotations

import base64
import io
import json
import os
import shutil
import subprocess
import tempfile
import unittest
import urllib.parse
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

import _support  # noqa: F401

import play_upload

PRIVATE_KEY = "-----BEGIN PRIVATE KEY-----\nNOT-A-REAL-KEY-SECRET-MATERIAL\n-----END PRIVATE KEY-----\n"
ACCOUNT = {
    "type": "service_account",
    "client_email": "uploader@refab-test.iam.gserviceaccount.com",
    "private_key": PRIVATE_KEY,
    "token_uri": "https://oauth2.googleapis.com/token",
}
TOKEN = "ya29.SECRET-ACCESS-TOKEN"


class FakeGoogle:
    def __init__(self, version_code: int = 100, fail: str | None = None) -> None:
        self.calls: list[tuple[str, str, dict, bytes | None]] = []
        self.version_code = version_code
        self.fail = fail

    def __call__(self, method: str, url: str, headers: dict, body: bytes | None):
        self.calls.append((method, url, headers, body))
        if self.fail and self.fail in url:
            return 403, {"error": {"code": 403, "message": "The caller does not have permission"}}
        if url.endswith("/token"):
            return 200, {"access_token": TOKEN, "token_type": "Bearer"}
        if url.endswith("/edits") and method == "POST":
            return 200, {"id": "edit-1"}
        if "/bundles?uploadType=media" in url:
            return 200, {"versionCode": self.version_code, "sha256": "x"}
        return 200, {}


def fake_sign(key: str, data: bytes) -> bytes:
    assert key == PRIVATE_KEY
    return b"signature-bytes"


class Upload(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.aab = Path(self._tmp.name) / "Refab_0.1.0.aab"
        self.aab.write_bytes(b"aab bytes")

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_uploads_to_internal_as_draft(self) -> None:
        google = FakeGoogle()
        log: list[str] = []
        code = play_upload.upload("app.refab.mobile", self.aab, "0.1.0", "- First.\n", ACCOUNT,
                                  http=google, sign=fake_sign, now=1_800_000_000, log=log.append)
        self.assertEqual(code, 100)
        methods = [(m, u.split("/applications/")[-1] if "/applications/" in u else u) for m, u, _, _ in google.calls]
        self.assertEqual(methods, [
            ("POST", "https://oauth2.googleapis.com/token"),
            ("POST", "app.refab.mobile/edits"),
            ("POST", "app.refab.mobile/edits/edit-1/bundles?uploadType=media"),
            ("PUT", "app.refab.mobile/edits/edit-1/tracks/internal"),
            ("POST", "app.refab.mobile/edits/edit-1:commit"),
        ])
        # The JWT: RS256, for this service account, the publisher scope, 10 minutes.
        form = urllib.parse.parse_qs(google.calls[0][3].decode())
        self.assertEqual(form["grant_type"], ["urn:ietf:params:oauth:grant-type:jwt-bearer"])
        header, claims, sig = form["assertion"][0].split(".")
        pad = lambda s: s + "=" * (-len(s) % 4)  # noqa: E731
        self.assertEqual(json.loads(base64.urlsafe_b64decode(pad(header))), {"alg": "RS256", "typ": "JWT"})
        c = json.loads(base64.urlsafe_b64decode(pad(claims)))
        self.assertEqual(c["iss"], ACCOUNT["client_email"])
        self.assertEqual(c["scope"], "https://www.googleapis.com/auth/androidpublisher")
        self.assertEqual(c["exp"] - c["iat"], 600)
        self.assertEqual(base64.urlsafe_b64decode(pad(sig)), b"signature-bytes")
        # The bundle goes up as bytes, with the token.
        _, _, headers, body = google.calls[2]
        self.assertEqual(body, b"aab bytes")
        self.assertEqual(headers["Authorization"], f"Bearer {TOKEN}")
        self.assertEqual(headers["Content-Type"], "application/octet-stream")
        # The track: internal, one draft release of this version code.
        track = json.loads(google.calls[3][3])
        self.assertEqual(track, {"track": "internal", "releases": [{
            "name": "0.1.0", "versionCodes": ["100"], "status": "draft",
            "releaseNotes": [{"language": "en-US", "text": "- First."}],
        }]})
        joined = "\n".join(log)
        for secret in (PRIVATE_KEY, "NOT-A-REAL-KEY", TOKEN):
            self.assertNotIn(secret, joined)

    def test_a_wrong_version_code_deletes_the_edit(self) -> None:
        google = FakeGoogle(version_code=99)
        with self.assertRaisesRegex(play_upload.PlayError, "version code 99"):
            play_upload.upload("app.refab.mobile", self.aab, "0.1.0", "", ACCOUNT,
                               http=google, sign=fake_sign, now=0, log=lambda _: None)
        self.assertEqual(google.calls[-1][0], "DELETE")
        self.assertFalse(any(u.endswith(":commit") for _, u, _, _ in google.calls))

    def test_errors_show_googles_message_and_no_secret(self) -> None:
        google = FakeGoogle(fail="/tracks/")
        with self.assertRaises(play_upload.PlayError) as e:
            play_upload.upload("app.refab.mobile", self.aab, "0.1.0", "", ACCOUNT,
                               http=google, sign=fake_sign, now=0, log=lambda _: None)
        self.assertIn("HTTP 403", str(e.exception))
        self.assertIn("does not have permission", str(e.exception))
        self.assertNotIn(TOKEN, str(e.exception))
        self.assertEqual(google.calls[-1][0], "DELETE")

    def test_main_prints_no_secret(self) -> None:
        google = FakeGoogle(fail="/token")
        out, err = io.StringIO(), io.StringIO()
        env = {"PLAY_SERVICE_ACCOUNT_JSON": json.dumps(ACCOUNT)}
        with mock.patch.dict(os.environ, env), redirect_stdout(out), redirect_stderr(err), \
                mock.patch.object(play_upload, "urllib_http", google), \
                mock.patch.object(play_upload, "openssl_sign", fake_sign):
            code = play_upload.main(["--package", "app.refab.mobile", "--aab", str(self.aab), "--version", "0.1.0"])
        self.assertEqual(code, 1)
        text = out.getvalue() + err.getvalue()
        self.assertIn("Google refused the service account (HTTP 403)", text)
        for secret in (PRIVATE_KEY, "NOT-A-REAL-KEY", TOKEN, ACCOUNT["client_email"]):
            self.assertNotIn(secret, text)

    def test_missing_or_bad_secret(self) -> None:
        with mock.patch.dict(os.environ, {"PLAY_SERVICE_ACCOUNT_JSON": ""}), redirect_stderr(io.StringIO()) as err:
            self.assertEqual(play_upload.main(["--package", "p", "--aab", str(self.aab), "--version", "0.1.0"]), 1)
        self.assertIn("is not set", err.getvalue())
        with self.assertRaisesRegex(play_upload.PlayError, "not JSON"):
            play_upload.load_account("{not json " + PRIVATE_KEY)
        with self.assertRaisesRegex(play_upload.PlayError, "no private_key"):
            play_upload.load_account(json.dumps({"client_email": "x"}))


@unittest.skipUnless(shutil.which("openssl"), "openssl not installed")
class OpensslSign(unittest.TestCase):
    def test_signs_rs256_and_leaves_no_key_file(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            key = Path(d) / "k.pem"
            pub = Path(d) / "k.pub"
            subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048",
                            "-out", str(key)], check=True, capture_output=True)
            subprocess.run(["openssl", "pkey", "-in", str(key), "-pubout", "-out", str(pub)],
                           check=True, capture_output=True)
            before = set(Path(tempfile.gettempdir()).glob("play-*"))
            sig = play_upload.openssl_sign(key.read_text(), b"header.claims")
            self.assertEqual(set(Path(tempfile.gettempdir()).glob("play-*")), before)
            (Path(d) / "sig").write_bytes(sig)
            (Path(d) / "data").write_bytes(b"header.claims")
            ok = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(pub), "-signature",
                                 str(Path(d) / "sig"), str(Path(d) / "data")], capture_output=True, text=True)
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

    def test_a_bad_key_fails_without_printing_it(self) -> None:
        with self.assertRaises(play_upload.PlayError) as e:
            play_upload.openssl_sign(PRIVATE_KEY, b"x")
        self.assertNotIn("NOT-A-REAL-KEY", str(e.exception))


if __name__ == "__main__":
    unittest.main()
