#!/usr/bin/env python3
"""Build, sign, and package the native Folira macOS .app bundle and .dmg installer."""

import argparse
import hashlib
import json
import os
import platform
import plistlib
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NAME = "Folira"
IDENTIFIER = "com.folira.desktop"
EXECUTABLE = "folira"
ICON_ICNS = ROOT / "assets/icon/Folira.icns"
DMG_BG_1X = ROOT / "assets/dmg/background.png"
DMG_BG_2X = ROOT / "assets/dmg/background@2x.png"

DMG_WINDOW_W = 660
DMG_WINDOW_H = 420
DMG_TITLEBAR_H = 28
DMG_ICON_SIZE = 128
DMG_APP_POS = (180, 212)
DMG_APPS_POS = (480, 212)


def run(*args, check=True):
    return subprocess.run([str(a) for a in args], cwd=ROOT, check=check)


def arch_label(target):
    if target:
        if target.startswith("aarch64-"):
            return "arm64"
        if target.startswith("x86_64-"):
            return "x86_64"
        return target
    machine = platform.machine().lower()
    return "arm64" if machine in ("arm64", "aarch64") else machine


def build_app(identity, target):
    if not ICON_ICNS.is_file():
        raise FileNotFoundError(f"Missing official app icon: {ICON_ICNS}")

    cargo_cmd = ["cargo", "build", "--release", "-p", EXECUTABLE]
    if target:
        cargo_cmd += ["--target", target]
    run(*cargo_cmd)

    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT
        )
    )
    version = next(p["version"] for p in metadata["packages"] if p["name"] == EXECUTABLE)
    target_dir = Path(metadata["target_directory"])
    binary = (
        target_dir / target / "release" / EXECUTABLE
        if target
        else target_dir / "release" / EXECUTABLE
    )

    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True)
    bundle = dist / f"{NAME}.app"
    if bundle.is_symlink():
        raise ValueError(f"Refusing to replace a symlink at {bundle}")
    if bundle.exists():
        with (bundle / "Contents/Info.plist").open("rb") as stream:
            if plistlib.load(stream)["CFBundleIdentifier"] != IDENTIFIER:
                raise ValueError(f"Different application at {bundle}")

    # Keep any existing bundle intact until staging and signing succeed.
    with tempfile.TemporaryDirectory(dir=dist) as tmp:
        work = Path(tmp)
        staged = work / bundle.name
        contents = staged / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "Resources").mkdir()
        shutil.copy2(binary, contents / "MacOS" / EXECUTABLE)
        shutil.copy2(ICON_ICNS, contents / "Resources/AppIcon.icns")

        locales_src = ROOT / "locales"
        locales_dst = contents / "Resources/locales"
        locales_dst.mkdir()
        bundle_locales = []
        for locale_file in sorted(locales_src.glob("*.json")):
            shutil.copy2(locale_file, locales_dst / locale_file.name)
            meta = json.loads(locale_file.read_text(encoding="utf-8")).get("_meta", {})
            code = meta.get("code")
            if code:
                bundle_locales.append(code.replace("-", "_"))

        info = dict(
            CFBundleIdentifier=IDENTIFIER,
            CFBundleName=NAME,
            CFBundleDisplayName=NAME,
            CFBundleExecutable=EXECUTABLE,
            CFBundlePackageType="APPL",
            CFBundleInfoDictionaryVersion="6.0",
            CFBundleShortVersionString=version,
            CFBundleVersion=version,
            CFBundleIconFile="AppIcon",
            CFBundleDevelopmentRegion="en",
            CFBundleLocalizations=bundle_locales or ["en"],
            NSHighResolutionCapable=True,
            LSMinimumSystemVersion="14.0",
            NSLocalNetworkUsageDescription="Share folders you select with devices on your local network.",
        )
        with (contents / "Info.plist").open("wb") as stream:
            plistlib.dump(info, stream)
        run("plutil", "-lint", contents / "Info.plist")

        sign_cmd = ["codesign", "--force", "--deep", "--sign", identity]
        if identity != "-":
            sign_cmd += ["--options", "runtime", "--timestamp"]
        sign_cmd.append(staged)
        run(*sign_cmd)
        run("codesign", "--verify", "--deep", "--strict", staged)

        previous = work / "previous.app"
        if bundle.exists():
            bundle.rename(previous)
        try:
            staged.rename(bundle)
        except OSError:
            if previous.exists():
                previous.rename(bundle)
            raise

    os.utime(bundle, None)
    run("codesign", "--verify", "--deep", "--strict", bundle)
    return bundle, version


def detach_volume(device):
    for attempt in range(5):
        res = run("hdiutil", "detach", device, check=False)
        if res.returncode == 0:
            return
        time.sleep(1 + attempt)
    run("hdiutil", "detach", "-force", device)


def style_dmg_window(mount_point):
    left, top = 200, 120
    right = left + DMG_WINDOW_W
    bottom = top + DMG_WINDOW_H + DMG_TITLEBAR_H
    posix_path = str(mount_point).replace('"', '\\"')
    bg_posix = str(mount_point / ".background/background.tiff").replace('"', '\\"')
    script = f"""
    set mountAlias to (POSIX file "{posix_path}") as alias
    set bgAlias to (POSIX file "{bg_posix}") as alias
    tell application "Finder"
        set targetFolder to folder mountAlias
        open targetFolder
        set win to container window of targetFolder
        set current view of win to icon view
        set toolbar visible of win to false
        set statusbar visible of win to false
        set bounds of win to {{{left}, {top}, {right}, {bottom}}}
        set opts to the icon view options of win
        set arrangement of opts to not arranged
        set icon size of opts to {DMG_ICON_SIZE}
        set text size of opts to 13
        set background picture of opts to bgAlias
        set position of item "{NAME}.app" of win to {{{DMG_APP_POS[0]}, {DMG_APP_POS[1]}}}
        set position of item "Applications" of win to {{{DMG_APPS_POS[0]}, {DMG_APPS_POS[1]}}}
        update targetFolder without registering applications
        delay 1
        close container window of targetFolder
        open targetFolder
        delay 1
        close container window of targetFolder
    end tell
    """
    run("osascript", "-e", script)


def build_dmg(bundle, version, identity, target):
    for asset in (DMG_BG_1X, DMG_BG_2X):
        if not asset.is_file():
            raise FileNotFoundError(f"Missing DMG background asset: {asset}")

    dist = ROOT / "dist"
    arch = arch_label(target)
    dmg_name = f"{NAME}-{version}-{arch}.dmg"
    final_dmg = dist / dmg_name

    with tempfile.TemporaryDirectory(dir=dist) as tmp:
        work = Path(tmp)
        stage = work / "stage"
        bg_dir = stage / ".background"
        bg_dir.mkdir(parents=True)

        run("ditto", bundle, stage / bundle.name)
        (stage / "Applications").symlink_to("/Applications")

        # Multi-resolution TIFF ensures crisp 1x & 2x Retina rendering in Finder.
        run(
            "tiffutil",
            "-cathidpicheck",
            DMG_BG_1X,
            DMG_BG_2X,
            "-out",
            bg_dir / "background.tiff",
        )

        rw_dmg = work / f"{NAME}-rw.dmg"
        run(
            "hdiutil",
            "create",
            "-volname",
            NAME,
            "-srcfolder",
            stage,
            "-ov",
            "-format",
            "UDRW",
            "-fs",
            "HFS+",
            "-fsargs",
            "-c c=64,a=16,e=16",
            rw_dmg,
        )

        attach_out = subprocess.check_output(
            [
                "hdiutil",
                "attach",
                "-readwrite",
                "-noverify",
                "-noautoopen",
                "-plist",
                str(rw_dmg),
            ],
            cwd=ROOT,
        )
        entities = plistlib.loads(attach_out)["system-entities"]
        mount_entry = next(e for e in entities if e.get("mount-point"))
        device = mount_entry["dev-entry"]
        mount_point = Path(mount_entry["mount-point"])

        try:
            vol_icon = mount_point / ".VolumeIcon.icns"
            shutil.copy2(ICON_ICNS, vol_icon)
            setfile = shutil.which("SetFile")
            if setfile:
                run(setfile, "-a", "C", mount_point)
            run("chflags", "hidden", mount_point / ".background", vol_icon)
            style_dmg_window(mount_point)
            run("sync")
            time.sleep(1)
        finally:
            detach_volume(device)

        staged_dmg = work / dmg_name
        run(
            "hdiutil",
            "convert",
            rw_dmg,
            "-format",
            "UDZO",
            "-imagekey",
            "zlib-level=9",
            "-ov",
            "-o",
            staged_dmg,
        )
        if identity != "-":
            run("codesign", "--force", "--sign", identity, "--timestamp", staged_dmg)
        run("hdiutil", "verify", staged_dmg)
        staged_dmg.replace(final_dmg)

    digest = hashlib.sha256(final_dmg.read_bytes()).hexdigest()
    sha_file = dist / f"{dmg_name}.sha256"
    sha_file.write_text(f"{digest}  {dmg_name}\n", encoding="utf-8")
    return final_dmg, sha_file


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--identity", default="-", help="Code signing identity (default ad hoc)")
    parser.add_argument("--target", default=None, help="Cargo target triple (e.g. aarch64-apple-darwin)")
    parser.add_argument("--app-only", action="store_true", help="Only build the .app bundle and skip .dmg")
    args = parser.parse_args()

    bundle, version = build_app(args.identity, args.target)
    print(bundle)
    if not args.app_only:
        dmg, sha = build_dmg(bundle, version, args.identity, args.target)
        print(dmg)
        print(sha)


if __name__ == "__main__":
    main()
