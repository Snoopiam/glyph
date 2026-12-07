"""Write winget manifests for a published Glyph release.

    python scripts/winget_manifest.py 0.1.4

Reads the installer's SHA-256 from the release's .sha256 asset and writes the three manifest
files to packaging/winget/<version>/. Check them with `winget validate --manifest <folder>`,
then submit with `wingetcreate submit <folder>` (or a PR to microsoft/winget-pkgs under
manifests/s/Snoopiam/Glyph/<version>/).
"""
import pathlib, re, sys, urllib.request

ID = "Snoopiam.Glyph"
REPO = "https://github.com/Snoopiam/glyph"
# Inno Setup registers the uninstall entry as "<AppId>_is1" (AppId from installer/glyph.iss)
PRODUCT_CODE = "{6F1C5A2E-3B7D-4C8E-9A1F-0D2B4E6C8A10}_is1"
SCHEMA = "1.10.0"


def main() -> int:
    if len(sys.argv) != 2 or not re.fullmatch(r"\d+\.\d+\.\d+", sys.argv[1]):
        print(__doc__)
        return 2
    v = sys.argv[1]
    setup = f"Glyph-v{v}-win64-setup.exe"
    url = f"{REPO}/releases/download/v{v}/{setup}"
    with urllib.request.urlopen(url + ".sha256") as r:
        sha = r.read().decode("ascii").split()[0].upper()
    if not re.fullmatch(r"[0-9A-F]{64}", sha):
        print(f"unexpected .sha256 content: {sha!r}")
        return 1
    head = f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{{kind}}.{SCHEMA}.schema.json\n"
    files = {
        f"{ID}.yaml": head.format(kind="version") + f"""
PackageIdentifier: {ID}
PackageVersion: {v}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: {SCHEMA}
""",
        f"{ID}.installer.yaml": head.format(kind="installer") + f"""
PackageIdentifier: {ID}
PackageVersion: {v}
MinimumOSVersion: 10.0.0.0
InstallerType: inno
Scope: user
InstallModes:
  - interactive
  - silent
  - silentWithProgress
UpgradeBehavior: install
ProductCode: '{PRODUCT_CODE}'
Protocols:
  - glyph
Commands:
  - glyph
  - glyph-mcp
Installers:
  - Architecture: x64
    InstallerUrl: {url}
    InstallerSha256: {sha}
ManifestType: installer
ManifestVersion: {SCHEMA}
""",
        f"{ID}.locale.en-US.yaml": head.format(kind="defaultLocale") + f"""
PackageIdentifier: {ID}
PackageVersion: {v}
PackageLocale: en-US
Publisher: Snoopiam
PublisherUrl: https://github.com/Snoopiam
PublisherSupportUrl: {REPO}/issues
PackageName: Glyph
PackageUrl: {REPO}
License: MIT
LicenseUrl: {REPO}/blob/main/LICENSE
ShortDescription: Icon Studio & Customizer for Windows
Description: Restyle every icon on your PC (file types, This PC and Recycle Bin, special folders, apps and whole folder trees) with a Figma-style icon editor. Changes are per user and every change can be restored.
Tags:
  - icons
  - customization
  - icon-editor
  - ico
  - personalization
ReleaseNotesUrl: {REPO}/releases/tag/v{v}
ManifestType: defaultLocale
ManifestVersion: {SCHEMA}
""",
    }
    out = pathlib.Path(__file__).resolve().parent.parent / "packaging" / "winget" / v
    out.mkdir(parents=True, exist_ok=True)
    for name, text in files.items():
        (out / name).write_text(text, encoding="utf-8")
    print(f"wrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
