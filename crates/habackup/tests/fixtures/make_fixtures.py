"""Generates the test backups with the reference SecureTar implementation.

    python -m venv .venv && .venv/bin/pip install securetar==2026.10.0
    .venv/bin/python crates/habackup/tests/fixtures/make_fixtures.py

Writes next to this script:
    v3.tar          SecureTar v3 (Argon2id + XChaCha20-Poly1305), > 1 MiB inner file, one uncompressed inner tar
    v2.tar          SecureTar v2 (AES-128-CBC with header)
    v1.tar          SecureTar v1 (AES-128-CBC, no header), written by hand as old Supervisor did
    plain.tar       unencrypted backup
    single_v3.tar.gz the encrypted homeassistant.tar.gz taken out of v3.tar
    manifest.json   key and sha256 of every extracted file
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import random
import shutil
import tarfile
import tempfile
from pathlib import Path

from cryptography.hazmat.primitives import padding
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from securetar import SecureTarArchive

KEY = "AB12-CD34-EF56-GH78-IJ90-KL12-MN34"
LEGACY_PASSWORD = "old password"
HERE = Path(__file__).resolve().parent

BACKUP_JSON = {
    "slug": "a1b2c3d4",
    "name": "Automatic backup 2026.11.3",
    "date": "2026-11-27T04:45:00.000000+00:00",
    "type": "partial",
    "supervisor_version": "2026.11.2",
    "extra": {"instance_id": "x", "with_automatic_settings": True},
    "homeassistant": {"version": "2026.11.3", "exclude_database": False, "size": 1.2},
    "compressed": True,
    "protected": True,
    "crypto": "aes128",
    "repositories": [],
    "addons": [{"slug": "core_mosquitto", "name": "Mosquitto broker", "version": "6.5.1", "size": 0.01}],
    "folders": ["share", "ssl"],
}


def build_config_tree(root: Path, big: bool) -> None:
    data = root / "data"
    (data / ".storage").mkdir(parents=True)
    (data / "deep" / "nested" / "dir").mkdir(parents=True)
    (data / "configuration.yaml").write_text("homeassistant:\n  name: Test\n", encoding="utf-8")
    (data / "secrets.yaml").write_text("api_key: 123\n", encoding="utf-8")
    (data / ".storage" / "core.config_entries").write_text('{"version": 1, "data": {"entries": []}}', encoding="utf-8")
    (data / "a:b?.txt").write_text("windows-invalid name\n", encoding="utf-8")
    (data / "con.yaml").write_text("reserved device name\n", encoding="utf-8")
    (data / "trailing.").write_text("trailing dot\n", encoding="utf-8")
    (data / "Case.txt").write_text("upper\n", encoding="utf-8")
    (data / "case.txt").write_text("lower\n", encoding="utf-8")
    (data / "empty.txt").write_bytes(b"")
    (data / "deep" / "nested" / "dir" / "file.txt").write_text("deep\n", encoding="utf-8")
    (data / "Grüße-日本語.txt").write_text("unicode name\n", encoding="utf-8")
    os.symlink("configuration.yaml", data / "link.yaml")
    os.link(data / "secrets.yaml", data / "secrets_hardlink.yaml")
    if big:
        (data / "blobs").mkdir()
        rng = random.Random(42)
        (data / "blobs" / "big.bin").write_bytes(rng.randbytes(1024 * 1024 + 300_000))
    (root / "homeassistant.json").write_text('{"version": "2026.11.3"}', encoding="utf-8")


def as_root(info: tarfile.TarInfo) -> tarfile.TarInfo:
    """Owner as in real backups (Supervisor runs as root), not whoever generated the fixtures."""
    info.uid = info.gid = 0
    info.uname = info.gname = "root"
    return info


def add_tree(tar: tarfile.TarFile, root: Path) -> None:
    for item in sorted(root.iterdir()):
        tar.add(item, arcname=item.name, recursive=True, filter=as_root)


def add_bytes(tar: tarfile.TarFile, name: str, data: bytes) -> None:
    info = as_root(tarfile.TarInfo(name))
    info.size = len(data)
    info.mtime = 1_764_218_700
    tar.addfile(info, io.BytesIO(data))


def write_backup(path: Path, password: str | None, version: int | None, tree: Path, big_tree: Path) -> None:
    kwargs = {"password": password} if password else {}
    if password and version:
        kwargs["create_version"] = version
    with SecureTarArchive(path, "w", **kwargs) as archive:
        add_bytes(archive.tar, "./backup.json", json.dumps(BACKUP_JSON, indent=2).encode())
        with archive.create_tar("./homeassistant.tar.gz", gzip=True) as inner:
            add_tree(inner, big_tree if version == 3 else tree)
        with archive.create_tar("./core_mosquitto.tar.gz", gzip=True) as inner:
            add_bytes(inner, "./addon.json", b'{"slug": "core_mosquitto"}')
            add_bytes(inner, "./data/options.json", b'{"logins": []}')
        with archive.create_tar("./share.tar.gz", gzip=True) as inner:
            add_bytes(inner, "./notes.txt", b"shared notes\n")
        if version == 3:
            with archive.create_tar("./ssl.tar", gzip=False) as inner:
                add_bytes(inner, "./fullchain.pem", b"-----BEGIN CERTIFICATE-----\n")


def legacy_encrypt(plaintext: bytes, password: str) -> bytes:
    key = password.encode()
    for _ in range(100):
        key = hashlib.sha256(key).digest()
    key = key[:16]
    salt = os.urandom(16)
    iv = key + salt
    for _ in range(100):
        iv = hashlib.sha256(iv).digest()
    padder = padding.PKCS7(128).padder()
    padded = padder.update(plaintext) + padder.finalize()
    encryptor = Cipher(algorithms.AES(key), modes.CBC(iv[:16])).encryptor()
    return salt + encryptor.update(padded) + encryptor.finalize()


def write_legacy(path: Path, tree: Path) -> None:
    inner = io.BytesIO()
    with tarfile.open(fileobj=inner, mode="w:gz") as tar:
        add_tree(tar, tree)
    with tarfile.open(path, "w", format=tarfile.PAX_FORMAT) as outer:
        add_bytes(outer, "./snapshot.json", json.dumps({**BACKUP_JSON, "addons": [], "folders": []}).encode())
        add_bytes(outer, "./homeassistant.tar.gz", legacy_encrypt(inner.getvalue(), LEGACY_PASSWORD))


def extract_member(archive: Path, name: str, target: Path) -> None:
    with tarfile.open(archive) as tar:
        member = tar.getmember(name)
        target.write_bytes(tar.extractfile(member).read())


def hashes(root: Path) -> dict[str, str]:
    out = {}
    for path in sorted(root.rglob("*")):
        if path.is_file() and not path.is_symlink():
            out[path.relative_to(root).as_posix()] = hashlib.sha256(path.read_bytes()).hexdigest()
    return out


def main() -> None:
    work = Path(tempfile.mkdtemp())
    try:
        tree = work / "tree"
        big_tree = work / "big"
        build_config_tree(tree, big=False)
        build_config_tree(big_tree, big=True)
        write_backup(HERE / "v3.tar", KEY, 3, tree, big_tree)
        write_backup(HERE / "v2.tar", KEY, 2, tree, big_tree)
        write_backup(HERE / "plain.tar", None, None, tree, big_tree)
        write_legacy(HERE / "v1.tar", tree)
        extract_member(HERE / "v3.tar", "homeassistant.tar.gz", HERE / "single_v3.tar.gz")
        manifest = {
            "key": KEY,
            "legacyPassword": LEGACY_PASSWORD,
            "tree": hashes(tree),
            "bigTree": hashes(big_tree),
        }
        (HERE / "manifest.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    finally:
        shutil.rmtree(work)


if __name__ == "__main__":
    main()
