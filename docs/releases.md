# Releases — which one do I download?

Releases are on [GitHub](https://github.com/gamingwithhomie/larp/releases) and mirrored (same files) on [Codeberg](https://codeberg.org/gamingwithhomie/larp/releases).

## One release per version

Every version is **one** release, tagged and titled `vX.Y.Z`, built from `main`. It holds the zips for every platform; the **Downloads** table at the top of its notes links them:

| For | Files |
|---|---|
| **Windows** — NVIDIA and AMD Radeon | `larp-vX.Y.Z-windows-FULL.zip` / `-UPDATE.zip` |
| **Linux / SteamOS / Proton** | `larp-vX.Y.Z-linux-proton-FULL.zip` / `-UPDATE.zip` |

There is one `larp.exe` for every GPU: it reads the card's vendor (and whether it runs under Wine) at start and takes the AMD and Wine paths by itself. AMD users no longer need a separate build. The Linux zips carry the same `larp.exe` plus the `linux/` scripts.

`FULL` is for a first install — the complete ready-to-run `Larp\` folder (`configure.cmd`, `series-x.cmd`, `series-s.cmd`, `bin\larp.exe`, `bin\dlss\`, `bin\fsr\`, `bin\D3D12\`, `bin\shader-replace\`). `UPDATE` goes over an existing `Larp\` folder (replaces `bin\larp.exe`, `bin\shader-replace\` and the launch scripts; your `options.ini`, `controls.ini`, `cache\`, `data\` and `game-dir.txt` stay untouched). **No separate base/CNF package is needed, and no game files are included** — you supply your own game folder.

- A release marked **Pre-release** is a test version; the one marked **Latest** is the one to play.
- The two releases below the current one are for rollback/bisecting only. **Don't use them for playing.**
- Up to `v1.1.11` there was a `larp.exe` per GPU vendor (`-windows-nvidia-`, `-windows-amd-` zips) and the AMD builds — up to `v1.1.8` the Linux test builds too — were separate releases (`vX.Y.Z-amd`, `vX.Y.Z-linux`), built from the `amd-test` and `linux-test` branches. Those releases stay where they are.
- **Archive** *(not on the Releases page)*: older builds (`v1.0.6`–`v1.0.11`, the date-based `Enhanced` builds, the DualSense test build, stock `1c2a608`) were removed from the Releases page to keep it readable. Their **git tags and source remain** in the repo (e.g. tag `v1c2a608-stock-original`, branch `stock-original`) — build from the tag if you ever need one.

Version numbers are `MAJOR.MINOR.PATCH`: patch = fixes, minor = new features, major = breaking changes.

## Updating without recompiling shaders

Extract a new FULL zip to a *new* folder, then copy `cache\`, `data\` and `game-dir.txt` from the old folder — or simply extract the **UPDATE** zip over your existing folder. Starting from an empty `cache\` forces a full shader recompile.

Since **v1.1.7 (PR #376)**, native Windows pipeline blobs are stored per adapter, driver version, and PIX mode (`cache\pipelines\blobs-windows-v1-<adapter>-<driver>-plain`), so driver updates automatically start a clean cache folder without colliding with older driver blobs. You can also relocate `cache\pipelines` to another drive with `LARP_PIPELINE_CACHE_DIR` or `pipeline_cache_dir` in `settings.ini` (**#512**).

**Release policy:** Patch releases (`v1.1.x`) stay **Cache: NONE** whenever possible; shader-translator upgrades are batched together into major milestones (such as `v1.2.0`) so users only recompile once.

## Shader/pipeline cache label (in every release's notes)

Every release states, right under its title, what updating from the previous release does to your cache — so you can skip an update if you don't want to recompile:

| Label | Meaning |
|---|---|
| **NONE** | No shader/pipeline recompile. Drop-in `larp.exe` update, first launch is normal. |
| **PARTIAL** | Only pipelines for new/changed features are created on first launch (a bit longer, not a full recompile). The existing shader cache is reused. |
| **FULL** | The shader translator or replacement shaders changed, so the first launch recompiles all shaders/pipelines (can take a while). Later launches reuse the new cache. Keep your `cache\` folder — it is invalidated automatically, deleting it changes nothing. |

Maintainers: the label is decided by whether `crates/larp-shader/`, `crates/larp-gpu/src/shader_cache.rs` or `shaders/replace/` changed since the previous tag (`git diff <prev-tag>..<tag> -- crates/larp-shader crates/larp-gpu/src/shader_cache.rs shaders`) — any change there means **FULL**; pipeline-only feature work is **PARTIAL**; neither is **NONE**. The cache key hashes the translator's sources, so with one `larp.exe` a translator fix made for one vendor is a **FULL** for every vendor.

## Verifying a download

Every release lists the SHA-256 of each zip in its Downloads block; `Larp\BUILD.txt` in each zip names the commit and the SHA-256 of `bin\larp.exe`. In PowerShell: `Get-FileHash .\the-file.zip -Algorithm SHA256`.

## Maintainers: publishing a version

Pushing the version tag publishes the release. Write the notes (cache label, changes, tests) in a file and tag `main` with them (`--cleanup=verbatim` keeps the notes' `##` headings, which git otherwise drops as comments):

```pwsh
git tag -a --cleanup=verbatim v1.2.0 -F notes.md
git push origin v1.2.0
```

The [`Release`](../.github/workflows/release.yml) workflow then checks that the tag is on `main`, runs the tests, builds `larp.exe` once, packs the four zips and publishes them as release `v1.2.0`, with the tag's message as its notes under a generated Downloads block. A tag without a message gets the Downloads block only; add the notes on the release page. *Run workflow* on the Actions page builds and publishes an existing tag again: the zips are replaced and the notes of the release kept (if the first run failed before there was a release, the notes are taken from the tag's message). Either way the workflow then starts the [Codeberg mirror](../.github/workflows/mirror.yml) with the tag, which copies the notes and the zips there (replacing zips of the same name).

To try the workflow without publishing a version, push a test tag (a version with a suffix, such as `v1.2.0-test1`) on a commit of `main` and give it to *Run workflow*. Pushing it publishes nothing (only plain `vX.Y.Z` tags do), though the mirror copies the tag to Codeberg as it does every tag. It is published as a pre-release, which GitHub does not offer as the latest release, and the next version does not take its third-party runtime from it. Delete the pre-release and the tag afterwards, on Codeberg too.

What it runs, and what you can run by hand:

- [`tools/release/package.py`](../tools/release/package.py) packs the zips from `target\release\larp.exe`, `target\shader-replace\`, [`packaging/`](../packaging) (the launch scripts and the package's text files), `docs\controls.example.ini` and `linux/`. The third-party runtime (`bin\D3D12`, `bin\dlss`, `bin\fsr`, the MSVC runtime) is not in the repository: it is carried over from the FULL zip of the newest earlier release (`--base`). The workflow stops if no earlier release has a Windows FULL zip. To change those files, publish a FULL zip that has the new ones, by hand, once.
- [`tools/release/publish.ps1`](../tools/release/publish.ps1) attaches the zips to the version's release and writes the Downloads block. It never creates or moves tags, refuses zips whose name is not `larp-vX.Y.Z-<build>-FULL.zip` / `-UPDATE.zip`, and after uploading compares size and SHA-256 with what GitHub serves. `-DryRun` shows the notes and the `gh` commands without changing anything; `-Prerelease` marks a test version.

```pwsh
cargo build --release -p larp
python tools\release\package.py --version 1.2.0 --exe target\release\larp.exe --shaders target\shader-replace --base ..\Larp-previous\Larp --out dist
powershell -ExecutionPolicy Bypass -File tools\release\publish.ps1 -Version 1.2.0 -Assets dist -Notes notes.md -DryRun
```
