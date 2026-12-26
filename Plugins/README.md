# UFD Plugins

Open **Plugins** in UFD 0.6.1 or later. Choose a compatible pack, review its scope and click **Install**. Use the same page to disable, update, roll back or remove it. No background updater or separate account.

| Pack | What it does |
| --- | --- |
| [HyperShield Web · AdBlock](adblock/) | Three strengths for advertising hosts. |
| [HyperShield Web · Metrics](metrics/) | Optional blocking of third-party measurement services. |

These packs work in the Windows embedded web view. They do not affect your system browser. Sites may break with filters on. Use the site's pause control to diagnose issues. A matched request is not proof of an ad or tracker.

## Format and trust

[The catalog](catalog.json) contains the API version, supported targets, host version range, required permission, byte size and SHA-256 of each versioned rule file. The desktop core checks the detached Ed25519 signature against a built-in public key before accepting the catalog. Source files use UTF-8 with LF endings. Each entry points to a JSON array of DNS suffixes with a minimum strength of 1, 2 or 3. Only the host evaluates these predicates. No scripts, native libraries, cookie access, network permission or page text are exposed to the packs.

To suggest a change, submit a pull request with a new versioned rule file, rationale and regression cases. Keep old payloads available for older clients. A maintainer reviews the list, advances the catalog revision and signs the exact catalog bytes. Only signed releases appear in the app.
