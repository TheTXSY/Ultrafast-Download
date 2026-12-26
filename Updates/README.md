# Portable component updates

Open **Plugins → App updates**. Choose **Check for updates**, or **Open offline manifest** and select a signed JSON file. Review the target version, file count and transfer size. Nothing is downloaded from the component store until you confirm. The manifest is fetched again and must match what was reviewed.

UFD assembles a new portable copy under `UFD Files/updates`. Matching files are copied from the current application directory. Changed files are verified against signed lengths and SHA-256 values. The new directory appears only when all checks pass. The running program, user files and current settings stay in place. To switch back, open the previous application. The new copy uses its own portable profile on Windows and Linux unless you supply `--data-dir`. macOS normally uses Application Support.

## Maintaining a feed

Use two clean unpacked builds for the same platform. Each needs its original `SHA256SUMS` and `sbom.cdx.json`. The signing tool runs on the maintainer's Windows machine and requires the existing protected key. Example command

```text
python -B tools/make_program_patch.py OLD NEW OUT --platform windows-x86_64 --revision 1
```

The tool checks package inventories, writes `OUT/BASE/PLATFORM.json` and includes only changed content under `OUT/BASE/objects/SHA256`. Keep the manifest and objects together for an offline handoff. For a public feed, place them under `Updates/` in this repository. Publish content objects before the manifest. Never commit credentials or a signing key. Use an increasing revision for each base and platform. A missing platform manifest means there is no published update.

Signatures cover a dedicated component domain and the exact manifest bytes. Each entry specifies a relative path, digest, size and executable flag. Clients reject incompatible platform or base versions, downgrades, invalid paths, changed confirmation digests and altered files. The installer does not run downloaded code. Signed components and declarative site packs use distinct validation paths.
