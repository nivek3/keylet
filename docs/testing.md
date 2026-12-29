# Testing

On macOS, install Node development dependencies from the repository root after checkout or a lockfile change.

```sh
pnpm --dir node install --frozen-lockfile --ignore-scripts
```

Run the same checks as the macOS CI job with one command.

```sh
bash scripts/check-native.sh --all
```

The script checks Rust formatting, runs Clippy with warnings treated as errors, runs workspace and Python packaging tests, builds the Node addon and declarations, checks TypeScript, and runs Node integration tests. It stops at the first failure. It sets `MACOSX_DEPLOYMENT_TARGET=14.0` to match the bridge build so Cargo can reuse compiled dependencies.

For just the Rust workspace and Python packaging tests, run `bash scripts/check-native.sh` without arguments. This needs no Node dependencies.

Rust tests cover derivation vectors, backup confirmation, protected Keychain queries, secure input, clipboard restrictions, the public catalog, deletion plans, and helper transport. Python tests validate packaging with synthetic public profile metadata and exercise universal-addon packaging with stub build tools. `pnpm --dir node test` first builds a separate debug addon for public-fixture transport tests covering both curves, key correspondence, authentication serialization, process isolation, and failure handling. Its fixture-only entry point is excluded from release builds and the npm package; public validation and release-artifact tests use the release addon.

Ed25519 tests check the Solana backend against official SLIP-0010 vectors and public mnemonic results captured before the backend replacement, including account paths, a passphrase, and the maximum hardened index. They also check secret and chain-code zeroization.

App discovery tests use synthetic bundles to cover renamed apps, executable metadata, and mismatched Bundle IDs. Invalid-input tests reject removed path overrides and unknown fields before discovery. These tests do not register or launch real apps.

## CI

The Ubuntu job runs `bash scripts/check-native.sh --portable` after the same Node install step. It generates declarations before checking TypeScript so the examples can import the package in a clean checkout, then runs Python packaging tests without building any native code. CI also runs `cargo audit` separately on Ubuntu.

PR updates cancel older `Checks` runs for the same PR. Each push to `main` has a unique concurrency group and completes independently, including documentation changes. PRs changing only Markdown or `docs/` files do not trigger `Checks`; mixed source and documentation changes still run both jobs. Manual runs remain available.

The repository currently has no required status checks. Before making either job required, replace the workflow-level PR path filter with job-level change detection and an always-running required result job; otherwise documentation-only PRs will wait for a check that never runs. GitHub documents this behavior in its [path-filter reference](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onpushpull_requestpull_request_targetpathspaths-ignore).

Node jobs cache the pnpm store through `setup-node`, keyed by `node/pnpm-lock.yaml`. Rust jobs use `Swatinem/rust-cache` for registry and dependency build outputs, without caching installed binaries. Ubuntu does not restore Rust outputs. Release workflows keep separate Rust caches because their universal release targets differ from the check job; signing assets and packaged releases are not cached.

The Python jobs build a macOS 14 wheel on both Apple Silicon and Intel, install each wheel in a clean environment, and verify the public import and input validation. A development wheel exercises both curves and helper failures with public fixtures. Only release wheels are uploaded. See [Python wheel testing](../python/README.md#build-and-test-a-wheel).

## Interactive checks

For **Import wallet**, use a disposable 24-word draft and try the following before saving.

- Choose 12 words with only one of the last 12 cells filled. The prompt must count that one cell without showing its contents. Try typing, pasting and pressing ⌘N while it is open. Cancel with **Keep editing**, Esc or a window switch. All words, passphrases and paste errors must survive.
- Confirm **Remove words** and verify the first 12 cells are unchanged. Reducing the count with an empty tail should skip the prompt. A complete 12-word paste should also replace a populated 24-word grid immediately.
- Select **No passphrase**, go back to wallet details and continue. The words and both passphrase fields should be empty. Only a new import should reset the selection.

Use an unfunded test wallet and complete authentication locally. Check creation, backup confirmation, import, key reads, cancellation, Touch ID or password fallback, and profile renewal. Do not send recovery phrases or private keys to chat. Automated tests do not delete real wallets or execute blockchain transactions.

Node SDK discovery: install and open a signed app with Bundle ID `com.nivek3.keylet`, then call the SDK. Rename or move the app, open it again so macOS registers the new location, and repeat. With multiple registered copies, confirm the SDK uses the system's preferred copy. Verify missing or invalid selected apps fail without filename-based fallback. Existing development apps with another ID are outside the SDK's lookup target; keep their signing/Keychain identity instead of changing it just to run this check.

Derived accounts: use the **Derived accounts** section in wallet details. Indices 0–9 come from the display cache (run **Sync from Keychain** once for wallets saved before caching); confirm they match the authenticated results. After authenticating an uncached index or custom path, reopen the wallet and confirm the remembered address shows without authentication; for an unsynced wallet, the same authentication also fills indices 0–9. Check Ethereum indices 0 and 2 against the SDK results, and Solana indices against the full paths `m/44'/501'/0'/0'` and `m/44'/501'/2'/0'`. Verify a custom full path, reject negative/overflowing indices and non-hardened Solana paths, and confirm the displayed path matches the query. Each uncached query must require fresh authentication; cancellation must leave no address result. Clicking **Address** authenticates, derives and copies in one step; the clipboard must contain only that address, shown in full while copied. Changing the curve, index, input mode, or path, and switching wallets (including through search), must clear the previous result. Check the form and wrapped address in the minimum window size.

Receiving address integrity: use a disposable wallet. Check both default address rows and the derived account row against independently derived addresses. An unchanged bound catalog should copy without a prompt. With a legacy catalog or a valid-looking stale address, the first copy should authenticate and rebuild the catalog. Cancel that prompt and confirm the requested address was never copied. Repeat after deleting and recreating the test wallet under the same name. Confirm the next successful copy belongs to the recreated wallet.


## npm release artifact

Follow [the Node release steps](../node/README.md#development-and-publishing) to build a universal tarball. Install the tarball in a clean Node project; do not use a source-directory symlink for this check. Confirm that importing the package works and an invalid wallet selection is rejected before helper discovery. Check the tarball file list for only package metadata, READMEs, `dist/index.js`, `dist/index.d.ts`, and `dist/keylet.node`. Run the public-fixture integration tests on both Apple Silicon and Intel before claiming support is verified on both.

Interactive clipboard regression: copy a test phrase, return to the wallet list, then open Sync from Keychain and leave authentication pending. The app's clipboard copy must already be cleared. New unrelated clipboard contents must remain untouched.

Clipboard shortcuts: verify Cmd+C, Cmd+X, and Cmd+V in wallet search, wallet details setup, and settings. In Import wallet, use Cmd+V to fill each masked field. Check that a multiline phrase fills the numbered grid in order, invalid word counts leave the grid intact and block import even after pasting a passphrase, **Show** reveals only the seed words, **Hide**, loss of focus and the 60-second timeout mask them without changing the draft, passphrase spaces are preserved, and the clipboard is unchanged. Cmd+C and Cmd+X must remain blocked. Check that all three shortcuts stay blocked in sidebar search on sensitive pages, during wallet creation, and on backup confirmation. Return to a public page and verify shortcuts work again. Try typing multiple words quickly with spaces, pressing Tab immediately after Cmd+V in a passphrase field, and switching away and back quickly. Verify the words occupy consecutive cells, the paste stays in the original field, and the words are hidden. Try Cmd+A then Cmd+V to replace each passphrase, and Cmd+V, Tab, Cmd+V to fill both. Check that Tab or Shift+Tab before paste selects the new target. If both replacements fail, each field must be corrected independently before import, even after pasting a valid phrase. Pasting one word then pressing Space should advance one cell. A valid address or public key with extra trailing digits must fail validation. The explicit seed-phrase Copy button must still work and retain its 60-second cleanup.

On the masked backup page, **Skip** must save without showing or copying the words. Reopen **Seed Phrase** from wallet details and verify that macOS authentication is required. **Show** must still lead to backup and verification.

In a signed build, open **Seed Phrase** for an unfunded test wallet. Click **Show**, use the Mac password fallback and press Return once. As soon as the original window regains focus, check that every numbered cell shows a word, the countdown starts and the button reads **Hide**. There should be only one system prompt. Repeat with Touch ID if available. Switch away and back immediately after the words appear, then repeat with a longer switch. Both must leave the words masked and require fresh authentication. Cancel a prompt and confirm that no words appear. Keep the phrase out of screenshots and logs.

Backup confirmation uses 12 masked fields with shuffled numeric labels. Enter each word at its original number. **Save** must reject incomplete, misplaced, or multiword entries. **Skip & save** saves without verifying the backup. **Cancel** discards setup. The order stays fixed while editing and is shuffled again when re-entering confirmation. Confirm that Tab moves through the displayed fields, returning to backup clears the entries, and Cmd+V cannot fill them. After **Skip & save**, verify that **Seed phrase** still requires fresh macOS authentication.

Node authentication regression: use an unfunded test wallet and the same Node process. With the app duration saved as **5 minutes**, call twice with `authTTL: 1`: only the first call should prompt. Wait over one second and call again: it should prompt again. With `authTTL: 0`, every call must prompt. In a running session, save the app duration as **0 minutes** and verify the next call prompts even with `authTTL: 300`. Cancel authentication, then explicitly retry and verify it can prompt again. Different Node processes must authenticate independently. App reveals and deletions must still use fresh authentication; do not delete a real wallet for this check.

Private key import: use disposable, unfunded keys with known public keys. Import one key per curve from **New Signer → Import Key** without a wallet, then use `signer import` with different names and the same keys via stdin. Verify public keys match, including after Sync from Keychain and restart. Try an existing name and a Solana keypair with one public byte changed. Both must fail without changing the original signer. Check that switching curves, cancelling, or losing focus clears the masked field. Sign a message and a digest, verify them independently, and confirm that cancelling authentication returns no signature.

Signer regression: use unfunded test signers. Create an Ed25519 signer and a secp256k1 signer, and derive a secp256k1 signer from a test wallet at a Bitcoin path such as `m/84'/0'/0'/0/0`; its public key must match the key derived from the same phrase and path by independent tooling. `sign` must reject a secp256k1 payload that is not exactly 32 bytes, and the signature must recover to the reported public key. For sessions, save **Reuse signer auth** as **5 minutes** and run `signer session <name> --ttl 60`: only the first request should prompt, and its prompt must state the window. After the window, the next request must prompt again. With `--ttl 0` or a saved value of **0 minutes**, every request must prompt, including in a session that is already running. A second session process must authenticate independently.

The SDK and signed app must be rebuilt together after changes to the private helper protocol. Automated fixtures verify transport and timing logic; they do not establish real macOS prompt reuse or password fallback behavior.
