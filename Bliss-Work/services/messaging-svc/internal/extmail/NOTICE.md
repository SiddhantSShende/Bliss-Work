# Third-party provenance — internal/extmail

Portions of this directory are derived from **Aerion**
(https://github.com/hkdb/aerion, mirrored at github.com/SiddhantSShende/aerion,
commit 7f50a62, v0.3.6), Copyright the Aerion authors, licensed under the
**Apache License 2.0**. The full licence text is in `LICENSE.aerion` next to this
file. Per section 4(b) of that licence, every file below that was modified from
the original says so in its header.

| File here | Derived from (Aerion) | What changed |
|---|---|---|
| `imapc/xoauth2.go` | `internal/imap/xoauth2.go` | username/token validated for control bytes (SASL injection) |
| `imapc/folders.go` | `internal/imap/client.go` `determineFolderType` | decoupled from Aerion types |
| `smtpc/compose.go` | `internal/smtp/message.go` | reduced to what BlissWork needs; header-injection tests added |
| `mimeparse/sanitize.go` | `internal/email/sanitizer.go` | **much stricter**: no `<style>`, `<link>`, `<meta>`, `data:` URLs or remote images (Aerion renders in a sandboxed desktop webview; this runs server-side) |

Everything else (`netguard`, the IMAP/SMTP clients, sync, storage) is original
BlissWork code that follows Aerion's approach. Deliberately NOT carried over:
`SecurityNone`, certificate TOFU / custom trust, STARTTLS-optional behaviour,
IMAP `ID` sending, the SQLite stores, the OS keyring, the OAuth loopback flow.

Runtime dependencies (all permissive): emersion/go-imap/v2 (MIT),
emersion/go-message (MIT), emersion/go-sasl (MIT), microcosm-cc/bluemonday (BSD-3).
