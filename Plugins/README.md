# UFD Plugins

Open **Plugins** in UFD 0.6.1 or later. Choose a compatible pack, review its scope and click **Install**. Use the same page to disable, update, roll back or remove it. No background updater or separate account.

| Pack | What it does |
| --- | --- |
| [HyperShield Web · AdBlock](adblock/) | Three strengths for advertising hosts. |
| [HyperShield Web · Metrics](metrics/) | Optional blocking of third-party measurement services. |

These filters work in the Windows embedded web view. They do not affect your system browser. Sites may break with filters on. Use the site's pause control to diagnose issues. A matched request is not proof of an ad or tracker.

### Discovery in 0.7.0

The [v3 catalog](catalog-v3.json) includes earlier packs and adds six optional extensions. Enable a pack, then refresh the link.

| Pack | What to try |
| --- | --- |
| [Media+](media-plus/) | Audio, video, HLS, DASH and caption fields in player data |
| [Developer+](developer-plus/) | Public GitHub repositories or branch folders, build artifacts and weight URLs |
| [Gallery+](gallery-plus/) | Full-resolution URLs in gallery metadata |
| [Academic+](academic-plus/) | Modern arXiv abstracts, citation metadata and supplemental datasets |
| [Cloud+](cloud-plus/) | Dropbox single-file shares and explicit export fields |
| [Archive+](archive-plus/) | Internet Archive item listings, Memento links and WARC downloads |

Listings are limited to 512 files and the document byte budget. Some branches with slashes require a direct file link. A partial listing cannot establish that a model is complete. Private collections, DRM and sign-in barriers still apply.

Use the [pack author guide](AUTHORING.md) to test and propose new selectors.

### Website and language packs in 0.6.2

The [v2 catalog](catalog-v2.json) keeps the original filter packs and adds cross-platform data packs. The original catalog remains available for 0.6.1.

| Pack | Scope |
| --- | --- |
| Gallery | Original and high-resolution image attributes, including PhotoSwipe |
| Player | Media sources, podcasts, HLS and DASH attributes |
| Library | PDFs, ebooks, attachments, slides, transcripts and captions |
| 繁體中文 | Converted interface text with a Simplified Chinese fallback |
| Español, 日本語, Deutsch | Common controls with an English fallback |

Each site rule names a host suffix or `*`, a bounded `data-` attribute and a media kind. The reader uses ordinary URL validation and keeps the site's access restrictions. It does not evaluate scripts from packs. Search again or reload the integrated web view after a change. Language packs contain plain strings keyed by the original labels, a culture name, fallback language and bounded sizing hint. No XAML, commands or executable code are loaded. Policy text uses a built-in language.

To propose a pack, add a versioned JSON file and a localized entry in [packs.json](packs.json). Use a fresh version for any changed payload. Maintainers sign the catalog using `python tools/sign_web_catalog.py --patches --revision N`, with N above the current revision. Only built-in starter versions work without a network download. Program files use an [independent signed manifest](../Updates/README.md).

## Format and trust

[The catalog](catalog.json) contains the API version, supported targets, host version range, required permission, byte size and SHA-256 of each versioned rule file. The desktop core checks the detached Ed25519 signature against a built-in public key before accepting the catalog. Source files use UTF-8 with LF endings. Each entry points to a JSON array of DNS suffixes with a minimum strength of 1, 2 or 3. Only the host evaluates these predicates. No scripts, native libraries, cookie access, network permission or page text are exposed to the packs.

To suggest a change, submit a pull request with a new versioned rule file, rationale and regression cases. Keep old payloads available for older clients. A maintainer reviews the list, advances the catalog revision and signs the exact catalog bytes. Only signed releases appear in the app.
