"""Test the native package just built from this checkout with scripts/package.py."""
import hashlib
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
import zipfile

if __package__:
    from . import smoke
else:
    import smoke


def test_native(directory):
    windows = os.name == "nt"
    suffix = ".zip" if windows else ".tar.gz"
    archives = list(directory.glob("QCOPC-*" + suffix))
    if len(archives) != 1:
        raise RuntimeError("Expected one native archive in target/packages")
    archive, = archives
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    assert Path(str(archive) + ".sha256").read_text().split()[0] == digest
    with tempfile.TemporaryDirectory() as tmp:
        if windows:
            with zipfile.ZipFile(archive) as z:
                z.extractall(tmp)
        else:
            with tarfile.open(archive) as z:
                z.extractall(tmp, filter="data")
        root = Path(tmp) / archive.name.removesuffix(suffix)
        assert not (root / "data").exists()
        assert not (root / "studio-data").exists()
        for asset in ["README.md", "docs/fleet.md", "docs/studio.md", "node/qcopc_node.py",
                      "node/local_studio.py", "node/studio.html"]:
            assert (root / asset).is_file(), asset
        for name in ["qcopc", "qcopc-worker", "qcopc-x-bridge", "qcopc-social",
                     "qcopc-hub", "qcopc-updater", "qcopc-shopify"]:
            assert (root / (name + (".exe" if windows else ""))).is_file()
        if windows:
            assert (root / "Start-QCOPC.cmd").is_file()
            assert (root / "Start-Studio.cmd").is_file()
            assert (root / "Start-Node.cmd").is_file()
        else:
            assert os.access(root / "Start-Node.command", os.X_OK)
        smoke.ROOT = root
        smoke.BINARY = root / ("qcopc.exe" if windows else "qcopc")
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(smoke.Smoke)
        if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
            raise SystemExit(1)


if __name__ == "__main__":
    test_native(smoke.ROOT / "target" / "packages")
