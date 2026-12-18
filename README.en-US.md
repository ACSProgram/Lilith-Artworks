<p align="center">
  <a href="./README.md">简体中文</a> | <strong>English</strong> | <a href="./README.ja-JP.md">日本語</a>
</p>

# Lilith Artworks

> The Chinese version of this README is the source text. If a translation differs from the Chinese version, the Chinese version prevails.

<p align="center">
  <img src=".github/assets/icon.png" alt="Lilith Artworks icon" width="96" />
</p>

<h1 align="center">Lilith Artworks</h1>

<p align="center">An integrated, lightweight, fully local tool for managing personal 2D artwork, versions, and assets</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-0.4.0--beta.1-0969da" alt="version" />
  <img src="https://img.shields.io/badge/status-dev-orange" alt="status" />
  <img src="https://img.shields.io/badge/system-Windows-0078d4" alt="system" />
  <img src="https://img.shields.io/badge/license-GPL--3.0--only-1a7f37" alt="license" />
</p>

<p align="center">
  <img src=".github/assets/demo.png" alt="Lilith Artworks main window: the Library on the left and the version history timeline of artwork “Creation 1” on the right" width="880" />
</p>

## Main features

### Library

Artworks are the basic unit of the application: version trees, history, assets, and publishing records all belong to an artwork. Artworks are stored as folders and support renaming, moving, reordering, searching, and the trash. Artwork data can also live outside the repository folder: the artwork tree's context menu can import an artwork from an external folder, offline artworks are marked separately, and external artworks can be relocated from the External artworks management page after moving to another machine. A repository is an ordinary folder and can be moved or copied at any time. Startup opens the start screen first, which checks the repository version and readability; creating or switching repositories happens there, and older repositories are upgraded there only after confirmation.

### Version management

Version management is the core of the application. A work file (PSD, CLIP, or any other format) is backed up after every change. Backups use a chunking algorithm to store only what changed since the previous version, so aside from the first snapshot, each later backup usually takes up very little extra space. Any version can be branched; branches can cross to form a version tree, and all branches can keep backing up at the same time. Each branch can have its own automatic backup interval and check method. Each backup automatically captures a canvas thumbnail, so thumbnails can be viewed and compared in the version list without exporting the original file.

### Pin board

Each artwork can contain multiple boards that gather reference images by category on one canvas. Images on the canvas can be moved, scaled, rotated, arranged, and layered. Annotations can be drawn directly on images with brushes, arrows, rectangles, and other tools, and text can be added. When a board is organized, it can be exported as a single image or as a whole board to PNG.

### Publishing and certification

Final artifact images can embed C2PA artwork information and an invisible TrustMark watermark. Before publishing, the result can be previewed and the file size estimated, and formal signing can include a timestamp. In the other direction, the application can identify this information in an image, and if the information was written by this application, it can automatically find the matching artwork and branch.

### Interface language

The interface is available in Simplified Chinese, English, and Japanese. Under Appearance in Settings, the interface language can follow the system or be fixed to one of the three languages. Switching takes effect immediately in the main window, error messages, progress descriptions, and tray menu, with no restart required.

## Usage notice

> This project is used by its author in a personal production environment over the long term, and the author makes every effort to keep it safe and reliable. The project is still at an early stage, however, and defects or stability issues may exist, so it cannot be guaranteed to work in every scenario. The author is not liable for possible data loss, and the application is not currently suitable as the only copy of artwork data.

Older repositories are not rewritten silently when opened: the start screen shows the current version and the target version; after confirmation, the new version is built in an upgrade temporary copy folder inside the repository. It replaces the original repository only after the build succeeds, and can roll back to the original repository on failure. The upgrade commits automatically when every artwork succeeds. If any artwork fails to migrate, the process stops at a decision point with only two choices: roll back, or continue and give up the version history of those artworks (image and finished files are kept). After a successful upgrade, older versions of the application cannot open the repository, and no downgrade is provided. **Back up before upgrading.**

### Reliability

Automated tests cover forced process termination, cancelling long operations, very large files, concurrent writes, and a full disk. [Conclusions and measured numbers are in the reliability report](docs/user/stress-test-report.md) (in Chinese; full rerun on the current version on 2026-12-18, including the 8 GiB large-file tier).

### Requirements

- Windows + WebView2 (included with Windows).
- The pin board requires a graphics adapter that supports WebGPU and BC7 texture compression. Without an available adapter, other features work as usual and the pin board displays an unavailable notice.

## Development and build

- Windows + Node.js 24 + stable Rust toolchain + Microsoft C++ Build Tools + WebView2.
- Run `npm ci` to install dependencies, then `npm run tauri -- dev` to start the application. See [CONTRIBUTING.md](CONTRIBUTING.md) for details.

## Documentation

The full index is in [docs/README.md](docs/README.md) (in Chinese): [reliability report](docs/user/stress-test-report.md), [security policy](SECURITY.md), [changelog](CHANGELOG.md), [system architecture](docs/architecture/overview.md), and [AI reading guide](docs/architecture/ai-reading-guide.md).

## License

Code created by project contributors is released under the [GNU General Public License v3.0 only](LICENSE). Distributing the complete application requires satisfying both GPL-3.0-only and the license and notice obligations that apply to the bundled third-party materials.

- Third-party software retains its respective copyright and license terms. A manually maintained summary of the main components is in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) (in Chinese); the complete list of bundled third-party licenses is generated by the release process and delivered with the installer (in the repository, it is `licenses/THIRD_PARTY_LICENSES.html`).
- The bundled **Adobe TrustMark model** (`src-tauri/resources/models/`) uses the MIT License provided by Adobe; see the original license text in [`src-tauri/resources/models/LICENSE`](src-tauri/resources/models/LICENSE).