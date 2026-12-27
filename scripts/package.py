"""Package only compiled binaries and public instructions, never local state."""
import argparse
import hashlib
from pathlib import Path
import platform
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
BINS = ["qcopc", "qcopc-worker", "qcopc-x-bridge", "qcopc-hub", "qcopc-shopify",
        "qcopc-social", "qcopc-updater"]


def package(target, system, arch, dest):
    dest.mkdir(parents=True, exist_ok=True)
    windows = system == "windows"
    folder = f"QCOPC-{system}-{arch}"
    output = dest / (folder + (".zip" if windows else ".tar.gz"))
    files = {name: ROOT / name for name in ("README.md", "CONTRACT.md")}
    for name in ("qcopc_node.py", "studio.html", "local_studio.py"):
        files["node/" + name] = ROOT / "node" / name
    for name in ("studio.md", "fleet.md", "nodes.png", "hub.md", "update.md", "erp.md", "shopify.md", "social.md", "x.md", "connectors.md", "worker.md", "agents.png", "overview.png", "media.png", "mobile.png"):
        files["docs/" + name] = ROOT / "docs" / name
    executables = [name + (".exe" if windows else "") for name in BINS]
    files.update({name: target / name for name in executables})
    if windows:
        files["Start-QCOPC.cmd"] = ROOT / "Start-QCOPC.cmd"
        files["Start-Studio.cmd"] = ROOT / "Start-Studio.cmd"
        files["Start-Node.cmd"] = ROOT / "Start-Node.cmd"
    else:
        files["Start-Node.command"] = ROOT / "Start-Node.command"
        executables.append("Start-Node.command")
    for path in files.values():
        if not path.is_file() or path.is_symlink():
            raise FileNotFoundError(path)
    if windows:
        with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as z:
            for name, path in files.items():
                if name.endswith(".cmd"):
                    z.writestr(folder + "/" + name, path.read_text().replace("\n", "\r\n"))
                else:
                    z.write(path, folder + "/" + name)
    else:
        with tarfile.open(output, "w:gz") as z:
            for name, path in files.items():
                info = z.gettarinfo(str(path), folder + "/" + name)
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                info.mode = 0o755 if name in executables else 0o644
                with path.open("rb") as f:
                    z.addfile(info, f)
    digest = hashlib.sha256(output.read_bytes()).hexdigest()
    (dest / (output.name + ".sha256")).write_text(f"{digest}  {output.name}\n", encoding="ascii")
    print(output.name, digest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=ROOT / "target" / "release")
    parser.add_argument("--system", choices=["linux", "windows", "macos"],
                        default={"Darwin":"macos", "Linux":"linux", "Windows":"windows"}.get(platform.system()))
    parser.add_argument("--arch", choices=["x86_64", "arm64"],
                        default="arm64" if platform.machine().lower() in ("arm64", "aarch64") else "x86_64")
    parser.add_argument("--dest", type=Path, default=ROOT / "target" / "packages")
    args = parser.parse_args()
    package(args.target, args.system, args.arch, args.dest)
