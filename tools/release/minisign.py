"""Check a Tauri updater signature without third-party code.

Tauri's updater signs with minisign (Ed25519). Its public key (in
tauri.conf.json, `plugins.updater.pubkey`) and each `.sig` file are the
minisign text files, base64-encoded once more:

  public key:  untrusted comment line, then base64("Ed" | key id (8) | key (32))
  signature:   untrusted comment line,
               base64(algorithm (2) | key id (8) | signature (64)),
               "trusted comment: timestamp:...<TAB>file:...<TAB>version:...",
               base64(global signature (64)) over signature | trusted comment

Algorithm "ED" signs the BLAKE2b-512 hash of the file (what Tauri writes);
"Ed" signs the file itself. The Ed25519 check below follows RFC 8032,
section 5.1.7, using only the standard library. It is used only to verify
our own release files, so speed and constant time do not matter.
"""

from __future__ import annotations

import base64
import binascii
import hashlib
from dataclasses import dataclass
from pathlib import Path

# --- Ed25519 verification (RFC 8032) ----------------------------------------

_P = 2**255 - 19
_L = 2**252 + 27742317777372353535851937790883648493
_D = -121665 * pow(121666, _P - 2, _P) % _P
_SQRT_M1 = pow(2, (_P - 1) // 4, _P)


def _recover_x(y: int, sign: int) -> int | None:
    if y >= _P:
        return None
    x2 = (y * y - 1) * pow(_D * y * y + 1, _P - 2, _P) % _P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (_P + 3) // 8, _P)
    if (x * x - x2) % _P != 0:
        x = x * _SQRT_M1 % _P
    if (x * x - x2) % _P != 0:
        return None
    if (x & 1) != sign:
        x = _P - x
    return x


def _decode_point(raw: bytes) -> tuple[int, int, int, int] | None:
    if len(raw) != 32:
        return None
    y = int.from_bytes(raw, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    if x is None:
        return None
    return (x, y, 1, x * y % _P)


def _add(p, q):
    a = (p[1] - p[0]) * (q[1] - q[0]) % _P
    b = (p[1] + p[0]) * (q[1] + q[0]) % _P
    c = 2 * p[3] * q[3] * _D % _P
    d = 2 * p[2] * q[2] % _P
    e, f, g, h = b - a, d - c, d + c, b + a
    return (e * f % _P, g * h % _P, f * g % _P, e * h % _P)


def _mul(s: int, p):
    q = (0, 1, 1, 0)
    while s > 0:
        if s & 1:
            q = _add(q, p)
        p = _add(p, p)
        s >>= 1
    return q


def _equal(p, q) -> bool:
    return (p[0] * q[2] - q[0] * p[2]) % _P == 0 and (p[1] * q[2] - q[1] * p[2]) % _P == 0


_BY = 4 * pow(5, _P - 2, _P) % _P
_B = (_recover_x(_BY, 0), _BY, 1, _recover_x(_BY, 0) * _BY % _P)


def ed25519_verify(public: bytes, message: bytes, signature: bytes) -> bool:
    if len(public) != 32 or len(signature) != 64:
        return False
    a = _decode_point(public)
    r = _decode_point(signature[:32])
    if a is None or r is None:
        return False
    s = int.from_bytes(signature[32:], "little")
    if s >= _L:
        return False
    h = int.from_bytes(hashlib.sha512(signature[:32] + public + message).digest(), "little") % _L
    return _equal(_mul(s, _B), _add(r, _mul(h, a)))


# --- minisign / Tauri formats -----------------------------------------------

class SignatureError(Exception):
    pass


@dataclass
class PublicKey:
    key_id: bytes
    key: bytes


@dataclass
class Signature:
    algorithm: bytes
    key_id: bytes
    signature: bytes
    trusted_comment: str
    global_signature: bytes

    def fields(self) -> dict[str, str]:
        """The trusted comment's tab-separated `name:value` fields."""
        out: dict[str, str] = {}
        for part in self.trusted_comment.split("\t"):
            name, sep, value = part.partition(":")
            if sep:
                out[name] = value
        return out


def _b64(text: str, what: str) -> bytes:
    try:
        return base64.b64decode(text.strip(), validate=True)
    except (binascii.Error, ValueError) as e:
        raise SignatureError(f"{what}: not base64") from e


def _lines(tauri_text: str, what: str) -> list[str]:
    try:
        inner = _b64(tauri_text, what).decode("utf-8")
    except UnicodeDecodeError as e:
        raise SignatureError(f"{what}: not text") from e
    return [line for line in inner.splitlines() if line.strip()]


def parse_public_key(tauri_text: str) -> PublicKey:
    lines = _lines(tauri_text, "public key")
    if len(lines) != 2 or not lines[0].startswith("untrusted comment:"):
        raise SignatureError("public key: not a minisign public key")
    raw = _b64(lines[1], "public key")
    if len(raw) != 42 or raw[:2] != b"Ed":
        raise SignatureError("public key: not an Ed25519 minisign key")
    return PublicKey(key_id=raw[2:10], key=raw[10:])


def parse_signature(tauri_text: str) -> Signature:
    lines = _lines(tauri_text, "signature")
    if (
        len(lines) != 4
        or not lines[0].startswith("untrusted comment:")
        or not lines[2].startswith("trusted comment: ")
    ):
        raise SignatureError("signature: not a minisign signature")
    raw = _b64(lines[1], "signature")
    if len(raw) != 74 or raw[:2] not in (b"Ed", b"ED"):
        raise SignatureError("signature: unknown algorithm")
    glob = _b64(lines[3], "signature")
    if len(glob) != 64:
        raise SignatureError("signature: bad global signature")
    return Signature(
        algorithm=raw[:2],
        key_id=raw[2:10],
        signature=raw[10:],
        trusted_comment=lines[2][len("trusted comment: "):],
        global_signature=glob,
    )


def _blake2b(path: Path) -> bytes:
    h = hashlib.blake2b(digest_size=64)
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.digest()


def verify_file(path: Path, signature_text: str, public_key_text: str) -> Signature:
    """Check `path` against a Tauri `.sig` text and public key; returns the signature.

    Raises SignatureError when anything does not verify.
    """
    pk = parse_public_key(public_key_text)
    sig = parse_signature(signature_text)
    if sig.key_id != pk.key_id:
        raise SignatureError(
            f"signature made with key {sig.key_id[::-1].hex().upper()}, "
            f"but the public key is {pk.key_id[::-1].hex().upper()}"
        )
    message = _blake2b(path) if sig.algorithm == b"ED" else path.read_bytes()
    if not ed25519_verify(pk.key, message, sig.signature):
        raise SignatureError(f"{path.name}: signature does not verify")
    if not ed25519_verify(pk.key, sig.signature + sig.trusted_comment.encode("utf-8"), sig.global_signature):
        raise SignatureError(f"{path.name}: trusted comment does not verify")
    return sig
