"""Prepare the stable update feed and the three legacy release assets."""

import argparse
import hashlib
import json
import re
from pathlib import Path

RELEASES = "https://github.com/ZackMount/Folira/releases"
ARCHS = ("arm64", "x86_64")


def release_notes(changelog, tag):
    heading = re.compile(rf"^## {re.escape(tag)}(?:\s|$)")
    body = []
    found = False
    for line in changelog.read_text(encoding="utf-8").splitlines():
        if found and line.startswith("## "):
            break
        if found and line.strip():
            body.append(line)
        if heading.match(line):
            found = True
    if not body:
        raise ValueError(f"No release notes for {tag} in {changelog.name}")
    return "\n".join(body)


def describe(path, tag):
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"Missing or empty release file: {path.name}")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return {
        "name": path.name,
        "browser_download_url": f"{RELEASES}/download/{tag}/{path.name}",
        "size": path.stat().st_size,
        "digest": f"sha256:{digest.hexdigest()}",
    }


def prepare(tag, assets, changelog, notes_file):
    component = r"(?:0|[1-9][0-9]*)"
    if not re.fullmatch(rf"v{component}\.{component}\.{component}", tag):
        raise ValueError(f"Expected a stable release tag, got {tag!r}")
    notes = release_notes(changelog, tag)
    names = [f"Folira-{tag[1:]}-{arch}.dmg" for arch in ARCHS]
    if sorted(path.name for path in assets.glob("*.dmg")) != names:
        raise ValueError(f"Expected exactly the two installers for {tag}")

    installers = [describe(assets / name, tag) for name in names]
    sums = []
    for item in installers:
        name = item["name"]
        line = f"{item['digest'][7:]}  {name}"
        if (assets / (name + ".sha256")).read_text(encoding="utf-8").strip() != line:
            raise ValueError(f"Installer checksum mismatch: {name}")
        sums.append(line)

    # Old clients fetch this exact asset by name, even when update.json exists.
    checksums = assets / "SHA256SUMS.txt"
    checksums.write_text("\n".join(sums) + "\n", encoding="utf-8")
    feed = {
        "schema_version": 1,
        "tag_name": tag,
        "html_url": f"{RELEASES}/tag/{tag}",
        "body": notes,
        "assets": [*installers, describe(checksums, tag)],
    }
    document = json.dumps(feed, ensure_ascii=False, indent=2) + "\n"
    if len(document.encode("utf-8")) > 512 * 1024:
        raise ValueError("Release metadata exceeds 512 KiB")
    notes_file.write_text(notes + "\n", encoding="utf-8")
    (assets / "update.json").write_text(document, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--assets", type=Path, required=True)
    parser.add_argument("--changelog", type=Path, default=Path("CHANGELOG.md"))
    parser.add_argument("--notes", type=Path, required=True)
    args = parser.parse_args()
    prepare(args.tag, args.assets, args.changelog, args.notes)
