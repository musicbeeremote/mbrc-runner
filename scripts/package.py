import argparse
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
COMMON = ["LICENSE", "README.md", "docs/setup.md", "docs/worker.md", "docs/roadmap.md", "docs/release.md"]
WINDOWS = ["profiles/plugin.ps1", "scripts/install-worker.ps1", "scripts/register-quic.ps1"]


def version_for(tag):
    with (ROOT / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?", version):
        raise SystemExit("Unsupported release version")
    if tag and tag != f"v{version}":
        raise SystemExit(f"Tag must match v{version}")
    return version


def make_installer(source, output, version):
    compiler = os.environ.get("MAKENSIS") or shutil.which("makensis")
    if not compiler:
        compiler = Path(os.environ["ProgramFiles(x86)"]) / "NSIS" / "makensis.exe"
    flag = "/" if os.name == "nt" else "-"
    definitions = {
        "VERSION": version,
        "NUMERIC_VERSION": version.split("-")[0],
        "SOURCE": source,
        "OUTPUT": output,
    }
    subprocess.run([
        compiler, f"{flag}V2", f"{flag}WX",
        *[f"{flag}D{key}={value}" for key, value in definitions.items()],
        ROOT / "installer/runner.nsi",
    ], check=True)


def package(platform, binary, dist, version):
    windows = platform == "windows"
    name = f"mbrc-runner-{version}-{platform}-x86_64"
    executable = "mbrc-runner.exe" if windows else "mbrc-runner"
    dist.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / name
        stage.mkdir()
        shutil.copy2(binary, stage / executable)
        for file in COMMON + (WINDOWS if windows else []):
            dest = stage / file
            dest.parent.mkdir(exist_ok=True)
            shutil.copyfile(ROOT / file, dest)
        if windows:
            with zipfile.ZipFile(dist / f"{name}.zip", "w", zipfile.ZIP_DEFLATED) as archive:
                for file in sorted(stage.rglob("*")):
                    if file.is_file():
                        archive.write(file, file.relative_to(tmp))
            make_installer(stage, dist / f"{name}-setup.exe", version)
        else:
            with tarfile.open(dist / f"{name}.tar.gz", "w:gz") as archive:
                archive.add(stage, arcname=name)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("platform", choices=["linux", "windows"])
    parser.add_argument("binary", type=Path)
    parser.add_argument("--dist", type=Path, default=ROOT / "target/dist")
    parser.add_argument("--tag")
    args = parser.parse_args()
    version = version_for(args.tag)
    reported = subprocess.check_output([args.binary.resolve(), "--version"], text=True).strip()
    if reported != f"mbrc-runner {version}":
        raise SystemExit("Executable version does not match Cargo.toml")
    package(args.platform, args.binary, args.dist.resolve(), version)


if __name__ == "__main__":
    main()
