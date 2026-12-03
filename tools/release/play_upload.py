"""Upload the AAB to Google Play's internal testing track, as a draft.

docs/specs/releases.md, step 9. Python's standard library and `openssl` only,
so the service account's key reaches no third-party code:

1. a JWT for the service account, signed RS256 by `openssl dgst -sign`
   (the key goes to openssl through a file only the runner user can read,
   in a private temporary folder, removed straight after);
2. an access token from Google's token endpoint;
3. an edit: upload the bundle, set the `internal` track to a draft release
   of that version code, commit the edit. On any failure the edit is deleted.

The key, the JWT and the access token are never printed. Errors show the
HTTP status and Google's message only.

Reads PLAY_SERVICE_ACCOUNT_JSON from the environment.

  python3 tools/release/play_upload.py --package app.refab.mobile \\
      --aab Refab_0.1.0.aab --version 0.1.0 --notes-file notes.txt
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Callable

sys.path.insert(0, str(Path(__file__).resolve().parent))
import versions  # noqa: E402

SCOPE = "https://www.googleapis.com/auth/androidpublisher"
API = "https://androidpublisher.googleapis.com/androidpublisher/v3/applications"
UPLOAD_API = "https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications"
TRACK = "internal"
SECRET_ENV = "PLAY_SERVICE_ACCOUNT_JSON"


class PlayError(Exception):
    pass


# (method, url, headers, body) -> (status, parsed JSON body)
Http = Callable[[str, str, dict, bytes | None], tuple[int, dict]]
# (private key PEM, data) -> RS256 signature
Signer = Callable[[str, bytes], bytes]


def _b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def openssl_sign(private_key_pem: str, data: bytes) -> bytes:
    if shutil.which("openssl") is None:
        raise PlayError("openssl is not installed")
    with tempfile.TemporaryDirectory(prefix="play-") as d:
        key = Path(d) / "sa.pem"
        fd = os.open(key, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(private_key_pem)
            done = subprocess.run(
                ["openssl", "dgst", "-sha256", "-sign", str(key)],
                input=data, capture_output=True, check=False,
            )
        finally:
            key.unlink(missing_ok=True)
    if done.returncode != 0:
        raise PlayError("openssl could not sign the token request (is the service account key valid?)")
    return done.stdout


def urllib_http(method: str, url: str, headers: dict, body: bytes | None) -> tuple[int, dict]:
    req = urllib.request.Request(url, data=body, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=600) as resp:
            raw = resp.read()
            status = resp.status
    except urllib.error.HTTPError as e:
        raw = e.read()
        status = e.code
    try:
        parsed = json.loads(raw) if raw else {}
    except ValueError:
        parsed = {}
    return status, parsed


def _google_message(body: dict) -> str:
    err = body.get("error")
    if isinstance(err, dict):
        return str(err.get("message", "")).strip()
    if isinstance(err, str):
        return " ".join(x for x in (err, str(body.get("error_description", ""))) if x).strip()
    return ""


def load_account(raw: str) -> dict:
    try:
        account = json.loads(raw)
    except ValueError as e:
        raise PlayError(f"{SECRET_ENV} is not JSON") from e
    for key in ("client_email", "private_key"):
        if not isinstance(account.get(key), str) or not account[key]:
            raise PlayError(f"{SECRET_ENV} has no {key}")
    return account


def access_token(account: dict, http: Http, sign: Signer, now: float) -> str:
    token_uri = account.get("token_uri") or "https://oauth2.googleapis.com/token"
    header = _b64url(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    claims = _b64url(json.dumps({
        "iss": account["client_email"],
        "scope": SCOPE,
        "aud": token_uri,
        "iat": int(now),
        "exp": int(now) + 600,
    }).encode())
    unsigned = f"{header}.{claims}".encode("ascii")
    jwt = unsigned.decode("ascii") + "." + _b64url(sign(account["private_key"], unsigned))
    body = urllib.parse.urlencode({
        "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
        "assertion": jwt,
    }).encode("ascii")
    status, resp = http("POST", token_uri, {"Content-Type": "application/x-www-form-urlencoded"}, body)
    token = resp.get("access_token")
    if status != 200 or not isinstance(token, str):
        raise PlayError(f"Google refused the service account (HTTP {status}): {_google_message(resp)}")
    return token


def upload(
    package: str, aab: Path, version: str, notes: str,
    account: dict, http: Http | None = None, sign: Signer | None = None,
    now: float | None = None, log: Callable[[str], None] = print,
) -> int:
    """Upload `aab` to the internal track as a draft; returns its version code."""
    http = http or urllib_http
    sign = sign or openssl_sign
    expected = versions.version_code(version)
    token = access_token(account, http, sign, time.time() if now is None else now)
    auth = {"Authorization": f"Bearer {token}"}
    app = f"{API}/{urllib.parse.quote(package)}"

    def call(method: str, url: str, what: str, body: bytes | None = None, ctype: str = "application/json") -> dict:
        headers = dict(auth)
        if body is not None:
            headers["Content-Type"] = ctype
        status, resp = http(method, url, headers, body)
        if status // 100 != 2:
            raise PlayError(f"{what} failed (HTTP {status}): {_google_message(resp)}")
        return resp

    edit = call("POST", f"{app}/edits", "Creating the edit", b"{}")
    edit_id = edit.get("id")
    if not isinstance(edit_id, str):
        raise PlayError("Creating the edit returned no id")
    edit_url = f"{app}/edits/{urllib.parse.quote(edit_id)}"
    committed = False
    try:
        log(f"Play: uploading {aab.name} ({aab.stat().st_size} bytes)")
        bundle = call(
            "POST",
            f"{UPLOAD_API}/{urllib.parse.quote(package)}/edits/{urllib.parse.quote(edit_id)}/bundles?uploadType=media",
            "Uploading the bundle", aab.read_bytes(), "application/octet-stream",
        )
        code = bundle.get("versionCode")
        if code != expected:
            raise PlayError(f"Play read version code {code} from the bundle, expected {expected} for {version}")
        release = {"name": version, "versionCodes": [str(code)], "status": "draft"}
        if notes.strip():
            release["releaseNotes"] = [{"language": "en-US", "text": notes.strip()[:500]}]
        call("PUT", f"{edit_url}/tracks/{TRACK}", "Setting the internal track",
             json.dumps({"track": TRACK, "releases": [release]}).encode())
        call("POST", f"{edit_url}:commit", "Committing the edit")
        committed = True
        log(f"Play: version code {code} ({version}) is a draft release on the {TRACK} testing track")
        return code
    finally:
        if not committed:
            try:
                http("DELETE", edit_url, dict(auth), None)
            except Exception:  # noqa: BLE001 - best effort; the edit expires anyway
                pass


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--package", required=True)
    ap.add_argument("--aab", required=True, type=Path)
    ap.add_argument("--version", required=True)
    ap.add_argument("--notes-file", type=Path)
    args = ap.parse_args(argv)
    raw = os.environ.get(SECRET_ENV, "")
    if not raw.strip():
        print(f"{SECRET_ENV} is not set: no Play upload.", file=sys.stderr)
        return 1
    try:
        notes = args.notes_file.read_text(encoding="utf-8") if args.notes_file else ""
        upload(args.package, args.aab, args.version, notes, load_account(raw))
    except PlayError as e:
        print(f"Play upload failed: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
