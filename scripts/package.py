import argparse
import json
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
COMMON = ["LICENSE", "README.md", "docs/setup.md", "docs/worker.md", "docs/roadmap.md", "docs/release.md", "docs/isolation.md"]
WINDOWS = ["scripts/update-runner.ps1", "scripts/tray-dialog.ps1", "profiles/plugin.ps1", "scripts/setup.ps1", "scripts/start-desktop.ps1", "scripts/desktop-action.ps1", "scripts/register-quic.ps1", "scripts/initialize-roles.ps1", "scripts/install-plugin.ps1"]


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


def write_notices(stage, platform):
    target = "x86_64-pc-windows-msvc" if platform == "windows" else "x86_64-unknown-linux-gnu"
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target,
    ], cwd=ROOT))
    crates = {
        f"{pkg['name']} v{pkg['version']}": pkg
        for pkg in metadata["packages"] if pkg["source"]
    }
    workspace = tuple(
        f"{pkg['name']} v{pkg['version']} ("
        for pkg in metadata["packages"] if pkg["id"] in metadata["workspace_members"]
    )
    packages = ["-p", "mbrc-runner"]
    if platform == "windows":
        packages.extend(["-p", "mbrc-tray"])
    tree = subprocess.check_output([
        "cargo", "tree", *packages, "--locked", "--target", target, "--edges", "normal",
        "--prefix", "none", "--format", "{p}", "--no-dedupe",
    ], cwd=ROOT, text=True)
    names = sorted({
        line.removesuffix(" (proc-macro)") for line in tree.splitlines()
        if line and not line.startswith(workspace)
    })
    if not names:
        raise SystemExit("Empty dependency list")
    with (stage / "THIRD-PARTY-NOTICES.txt").open("w", encoding="utf-8", newline="\n") as out:
        for name in names:
            pkg = crates[name]
            directory = Path(pkg["manifest_path"]).parent
            files = sorted(
                f for f in directory.iterdir()
                if f.is_file() and f.name.upper().startswith(
                    ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")
                )
            )
            if not files:
                raise SystemExit(f"Missing license text for {name}")
            print(name, pkg["license"], sep="  ", file=out)
            for file in files:
                print(file.name, file.read_text(encoding="utf-8"), sep="\n", file=out)


def package(platform, binary, dist, version):
    windows = platform == "windows"
    name = f"mbrc-runner-{version}-{platform}-x86_64"
    executable = "mbrc-runner.exe" if windows else "mbrc-runner"
    dist.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / name
        stage.mkdir()
        write_notices(stage, platform)
        shutil.copy2(binary, stage / executable)
        for file in COMMON + (WINDOWS if windows else ["skills/mbrc-runner/SKILL.md"]):
            dest = stage / file
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / file, dest)
        if windows:
            if version != tomllib.loads((ROOT / "tray/Cargo.toml").read_text())["package"]["version"]:
                raise SystemExit("Tray package version mismatch")
            for role in ("broker", "builder", "desktop", "worker", "tray", "tray-agent"):
                component = binary.with_name(f"mbrc-{role}.exe")
                shutil.copy2(component, stage / component.name)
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
