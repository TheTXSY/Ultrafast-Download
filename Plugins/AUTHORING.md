# Author a discovery pack

Use a JSON array of 1–16 rules. Each rule selects a field that already contains an HTTP or HTTPS resource URL. The source page provides the base URL for relative paths. A pack cannot run JavaScript, read a profile, install executables or specify arbitrary network requests.

For example, save the following as `demo.json`.

```json
[
  {"host":"example.org","attribute":"data-master-file","kind":"video"},
  {"host":"example.org","attribute":"json:lectureNotesUrl","kind":"file"}
]
```

Save this sample page as `example.html`.

```html
<video data-master-file="/lesson/recording"></video>
<script type="application/json">{"course":{"lectureNotesUrl":"notes/01"}}</script>
```

Run the local comparison with an existing UFD profile after reviewing the usage policy.

```sh
ufd test-pack demo.json example.html --url https://example.org/course/
```

Expect one video at `/lesson/recording` and one file at `/course/notes/01`. Only additions and type changes relative to the native HTML parser appear. No pack is installed, no website is contacted and no adapter is run. Use synthetic HTML without private page data. The HTML limit is 2 MiB. The pack limit is 128 KiB.

## Select fields

| Key | Meaning |
| --- | --- |
| `host` | Lowercase host and subdomains. Use `*` only for fields with consistent meaning across sites. |
| `data-…` | Exact HTML attribute. Lowercase ASCII, digits and hyphens only. |
| `json:…` | Exact, case-sensitive field in parsed configuration data. Accepts strings and the first 64 entries of a string array. Other values are ignored. |
| `meta:…` | Name or property of a metadata tag with a content value. |
| `link:…` | Relationship token of a link with an href. |
| `kind` | One of `video`, `audio`, `playlist`, `file` or `image`. |

The last four field selectors go in `attribute`. Adapters are reserved for a fixed set of host and operation pairs reviewed in the Rust core. A new network adapter needs a core change. Selectors can be distributed independently.

## Propose and install

1. Add a new immutable `Plugins/<id>/<version>.json` and localized description in `extensions.json`. Include positive and negative examples for the test matrix. Keep third-party scripts and credentials out of fixtures.
2. Maintainers review the permission and selectors. The existing catalog maintainer can sign with `python tools/sign_web_catalog.py --extensions --revision N` using a fresh revision. The CLI trusts the project's built-in public key. Never distribute the signing key.
3. Run `ufd packs list` and check the version, target, declared permissions and catalog revision. For updates, use `ufd packs refresh`. The shipped catalog works offline.
4. Run `ufd packs install media-plus --revision 5` for the initial 0.7.0 catalog. Replace the revision with the one you reviewed. Use `--file Plugins/media-plus/1.0.0.json` for a local copy. Its exact digest and size must match the catalog.
5. Run `ufd packs disable media-plus`, `enable`, `rollback` or `remove` with the pack ID as needed. Rollback needs a previously installed version.

Reviewed local WASM providers use the separate [WASM interface](../docs/technical-reference.md). The signed pack catalog does not install community executables.
