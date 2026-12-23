# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.41.0] - 2026-12-23

### Added
- **Removable volumes on macOS and Linux**:
  - Lymic now detects SD cards and external drives on macOS and Linux, including those already connected at startup, and resumes their watched folders when they are reconnected, even under a different path. Linux requires UDisks2, which most desktop distributions include. Volumes without a filesystem UUID are ignored. Folders you already watch on such a drive are recognized the next time it is connected.
  - The Snap declares the `udisks2` interface. Until the Snap Store connects it automatically, run `sudo snap connect lymic:udisks2` and restart Lymic.

### Changed
- **Immich v4**: Lymic uses the current Immich endpoints for favorites, archiving and search, and falls back to the previous ones on older servers.
- **Snap sign-in**: The documentation now tells Snap users to run `sudo snap connect lymic:password-manager-service`, which Lymic needs to store the API key.

### Fixed
- **Cards that share a drive letter or name**: A second card that is connected at the path another card used before now resumes its own watched folder. Until the other card returns, its folder is listed under `disconnected-volume:/`.

### Security
- **Downloads**: The save dialog for a single photo or video is now opened by the native part of Lymic, so the app's web view can no longer choose where a file is written. A download stops if you sign out while the dialog is open.
- **Signing out**: Requests that are still running can no longer bring back the credentials or cached thumbnails of the signed-out account.
- **Cached media**: Thumbnails, previews and videos are no longer kept in the web view's own cache. On Windows, the cache left by earlier versions is cleared once at startup.
- **Hardening**: Limits on the size of profile and person image responses, stricter checks of media types and asset IDs, a tighter content security policy, and external links limited to `http` and `https`.

## [0.40.0] - 2026-11-25

### Added
- **Virtual Library: failed opens**:
  - When a photo in the Virtual Library cannot be opened because Immich is unreachable, your sign-in expired (HTTP 401 or 403) or the photo was removed from Immich, the open now fails promptly with a matching Windows error instead of hanging: Lymic gives up on a server that does not answer after 15 seconds (30 seconds of silence in the middle of a download) and never retries on its own. A photo removed from Immich is reported as not found.
  - Lymic shows one notice per problem, not one per photo: a banner and an activity log entry that name the photo. Further failures of the same kind are not announced again until the problem has been gone, or quiet for five minutes. When the sign-in expired, the notice offers "Sign in again", which asks for a new API key for the same server without logging you out. Available in all supported languages.
  - Closing the program that opened a photo, or cancelling the copy, now stops the download from Immich. **Not yet verified in Explorer**: see `docs/virtual-library-verification.md`.
- **Virtual Library stays current (refresh)**:
  - Folders of the Virtual Library you have already opened are compared with Immich when Lymic starts, every 10 minutes and when you choose **Refresh Library** in the Virtual Library settings (shown while it is turned on). New photos and albums appear, changed ones are updated and ones removed in Immich disappear. Folders you have never opened are not touched until you open them.
  - Only placeholders Lymic created are updated or removed. Your own files in the folder, and photos you changed after opening them, are left as they are, and nothing is removed when Immich cannot be reached. A refresh that is already running is never started a second time: **Refresh Library** waits for it and then refreshes once more. Available in all supported languages.
- **Virtual Library cleanup on disable and logout**:
  - Turning the Virtual Library off, or logging out while it is on, first asks for a confirmation that says Lymic removes the placeholders and every original it downloaded into the folder, including hydrated files and files you set to always keep on this device, and that files which are not placeholders and were not created by Lymic stay in place together with their folder. After you confirm, Lymic stops serving the folder, unregisters the Windows sync folder and removes everything it created: placeholders, downloaded originals (also pinned ones) and the folders it made.
  - Files Lymic did not create are never deleted, nor is a folder that still holds one. A placeholder you edited or moved is treated as yours. If anything is left, a notice names the folder and the files; items that could not be removed are listed with the reason, and turning the Virtual Library on and off again tries once more. Logging out always completes, and the Virtual Library is off afterwards. The cleanup also works when Lymic was not serving the folder, for example after a crash. Available in all supported languages.
  - Not verified in Explorer yet (see `docs/virtual-library-verification.md`), and what Windows leaves behind when the Store package is uninstalled is not known: if a Lymic folder remains after an uninstall, delete it in Explorer, or reinstall Lymic, enable and disable the Virtual Library.
- **Virtual Library in Windows Explorer (tracer bullet)**:
  - Enabling the Virtual Library in the Microsoft Store version of Lymic now registers the folder as a Windows sync folder and shows your Immich Library there as read-only placeholders (`All Photos`, `Albums`). Opening a folder creates only that folder's placeholders, and opening a file downloads the full original from Immich. It is read-only: nothing is ever written to Immich. **Not yet verified in Explorer**: see `docs/virtual-library-verification.md`.
  - If the chosen folder is inside, or contains, another cloud sync folder such as OneDrive, Lymic asks for another folder instead of registering. The folder cannot be changed while the Virtual Library is enabled. Available in all supported languages.
  - Delete and rename protection and refresh are separate, later changes.
- **Virtual Library settings section**:
  - Settings gain a Virtual Library section with an enable toggle whose state is kept across restarts. The section appears only in the Microsoft Store version of Lymic on Windows when it runs as an installed package; it is absent on macOS, Linux, the GitHub installer and unpackaged runs. The toggle has no effect on files yet.
  - The section shows the folder the Virtual Library will use, by default `Lymic` inside your Windows Pictures folder (also when Pictures is redirected), and lets you choose another folder. A Watched Folder cannot be inside, the same as, or a parent of that folder: adding one is rejected with an explanation, and the Virtual Library cannot be enabled while such a Watched Folder exists; the message names it. Available in all supported languages.
- **Archive from Photos and Favorites**:
  - Select photos and videos in Photos or Favorites and choose Archive. It runs at once without a confirmation: the assets that changed leave the view and Photos, the ones that did not stay selected, and the message gives the counts. A key without the `asset.update` permission gets a message that names it. Archived assets show in the Archive the next time it is opened; a Favorite that is archived stays a Favorite but is hidden in Photos and Favorites, as in Immich's web app. Available in all supported languages.
- **Archive from Albums, People, Places, Memories, Tags and Search**:
  - Select photos and videos in an Album, Person, Place, Memory or Tag Timeline or in the Search results and choose Archive. These views show archived and other assets together, so the assets stay in the list; an asset that is already archived is not an error. Assets that could not be archived stay selected, and the messages are the same as in Photos. Assets Immich lists as hidden (such as a Live Photo's video) are left out of the Archive and counted as not archived. Archiving also removes the assets from the Photo Timeline at once. Available in all supported languages.
- **Archive from the Lightbox**:
  - The Lightbox of Photos, Favorites, Albums, People, Places, Memories, Tags and Search results has an Archive button for the open photo or video. It runs at once without a confirmation and shows the next one (the archived asset leaves Photos and Favorites); it closes only when none is left. While it runs, navigation and the other actions wait. Failures and a missing `asset.update` permission are reported in the Lightbox, which keeps the asset open to retry. Not offered in Trash or on the Map.
  - In Albums, People, Places, Memories, Tags and Search results the button follows the open item: Archive for a photo or video in Photos, Unarchive for an archived one, and no button for a locked or hidden one (such as a Live Photo's video) or when its details cannot be loaded. After it runs, the item stays in the list, the Lightbox stays on it, the button flips and a short message says so; the Search results stay as they were. Available in all supported languages.
- **Unarchive from the Archive Timeline**:
  - Select archived assets in the Archive and choose Unarchive. It runs at once without a confirmation: the assets that changed leave the view, the ones that did not stay selected, and the message gives the counts. A key without the `asset.update` permission gets a message that names it. The Photo Timeline shows the unarchived assets the next time it is opened from another view.
  - The Lightbox of the Archive has an Unarchive button for the open photo or video with the same behaviour: it runs at once, shows the next archived asset and closes only when none is left.
  - Lymic only switches visibility between `timeline` and `archive` (ADR-0012); Synchronization never touches the archive status. Available in all supported languages.
- **Move to Trash**:
  - Move photos and videos to the Immich trash from the Lightbox, and from the multi-selection of every view that shows them: Photos, Favorites, Archive, Albums, People, Places, Memories, Tags and Search results. The Map View offers it in its Lightbox. The Trash view does not offer it; it keeps Restore and Download.
  - Asks for confirmation naming the count and says the items can be restored in the Trash. Moved items leave the view at once; items Immich refuses (for example in a shared Album you do not own) stay visible and selected so you can retry, and the message says how many could not be moved.
  - It is a soft delete: Lymic never deletes permanently, never empties the trash and never trashes on its own, and local files are never touched. A local file whose copy was moved to the trash is reported as a Trashed Duplicate in the activity log and is not uploaded again.
  - Needs the `asset.delete` API key permission, the same one Restore needs; a key without it gets a message naming the permission. Verified against Immich v3.4.1 only; no minimum Immich version is claimed.
  - Photos, Explore, Tags and the Albums list reload the next time you open them (or return to them, including Back from an Album) after something was moved, so a trashed item no longer shows or counts there. If Moving to Trash stops partway (for example the server becomes unavailable), the items that were already moved leave the view, the rest stay, and the message says why it stopped. Available in all supported languages.

### Changed
- The README, the documentation and the permission table no longer say that Lymic never deletes anything; they describe Move to Trash and name `asset.delete` for both Restore and Move to Trash.

## [0.30.0] - 2026-11-17

### Added
- **Explore Overview, Places, and Memories**:
  - Adds an Explore Overview showing Recognized People, Places, and Memories sections, with dedicated All Places, All Memories, Place Timeline, and Memory Timeline views.
- **Favorites view**:
  - Adds a dedicated Favorites view showing favorited assets in the shared timeline with live unfavoriting support.
- **Tags view and Tag Timeline**:
  - Adds a Tags entry after Albums that shows your Immich Tags as a tree following their hierarchy: siblings sorted by name, each row showing the Tag's own name and a colour dot when Immich has a colour, the top level expanded and deeper levels collapsed (your choices are kept for the session). A Tag whose parent cannot be found stays at the top level.
  - Selecting a Tag opens its Tag Timeline in the shared timeline (masonry, Timeline Scrubber, Lightbox, Thumbnail Cache, Favorite, Download and Add to Album), titled with the Tag's full path, for example `Travel/Italy/Rome`. Lymic shows whatever Immich returns for the Tag and adds no descendant logic of its own.
  - The Lightbox shows the Tags of a photo as read-only chips in the Info panel (nothing is shown when an asset has no Tags or the server does not report them); selecting a chip opens that Tag's Tag Timeline. Back returns to the view you came from at its scroll position, and a chain of chips returns to where it started. The Tags tree keeps its own scroll position.
  - The tree reloads when you open it, when a Synchronization finishes while you are looking at it, and on return if a Synchronization finished elsewhere; an already loaded tree stays visible when Immich cannot be reached. A Tag Timeline that fails to load shows the shared load error.
  - Read-only: Lymic never creates, renames, assigns or deletes Tags, and Synchronization does not apply them. Needs the `tag.read` API key permission for the tree and `asset.read` for a Tag Timeline; a key without `tag.read` names the missing permission and disables only the Tags view. Available in all supported languages and operable with the keyboard and a screen reader (tree roles, expanded state).
  - Not verified against a live Immich server (see the application map): whether a parent Tag's timeline includes its child Tags' photos, and the Immich release that introduced the Tag filter on timelines and the Tags of asset details; no minimum version is claimed.
- **Search**:
  - A search bar at the top of every view searches your whole Immich Library read-only; it never changes a Remote Asset. It needs the `asset.read` API key permission and Immich 3.2 or later (an older server shows an "unsupported" message naming the required version, and every other view keeps working). Search sends only Immich's structured `filter`.
  - **Search Modes**, one at a time, chosen in the panel beside the search field: Context (default; what a photo shows, via Immich's smart search), Filename, Description, Folder Path and OCR (text recognized in the media). Filename, Description and Folder Path match "contains" without regard to case or accents, with `%` and `_` searched literally. Context is disabled with an explanation, and Filename becomes the default, when the Immich Server has Smart Search switched off; OCR is disabled with an explanation when the server has OCR switched off. A Search can consist of Search Filters alone, also while Context is selected.
  - **Search Filters**, all applied together: Recognized People (several mean all of them; named people first, unnamed ones also selectable; needs `person.read`, and a key without it disables only this filter), Tags (chosen from the Tag hierarchy, several mean all of them, only the chosen Tags count and not their child Tags; needs `tag.read`, and a key without it disables only this filter and names the permission), date range (from the start of the first local day to the end of the last local day, either bound optional, a start after the end is rejected), media type (All, Images or Videos), camera make, model and lens model, Location (country, state or region, city), Rating (one exact star level, selecting it again clears it) and the display options Favorites, Archived Assets (only archived Remote Assets; left out otherwise) and Unfiled Assets (in no Album). **Open Archive** beside the display options switches to the Archive view.
  - Camera values and the country and state of a Location are chosen only from the suggestions Immich offers (typing narrows the list), because Immich compares them exactly; models are limited to the chosen make and states to the chosen country. The city comes from the city listing of the Explore Places. Trashed Remote Assets are never part of a Search.
  - **Search Results** without a Context text open chronologically in the shared timeline (Timeline Buckets, Timeline Scrubber, Lightbox, Thumbnail Cache, Favorite, Download and Add to Album): at most the 5,000 newest results are loaded and a notice says when a Search was cut. A Context text shows the results in order of relevance as a flat grid without Timeline Buckets or Scrubber, 100 per page, loading further pages while you scroll, up to the best 1,000 results with a notice when that limit was reached; a failed further page keeps the pages already shown and offers Retry. Context Search Results are requested in a growing window because Immich's structured smart search cannot be paged.
  - The text, Search Mode and Search Filters are kept in memory for the session and reset by the clear control and on sign-out. Back returns to the view you searched from at its scroll position.
  - Includes unsupported, unauthorized, permission, unavailable, offline and empty states in all supported languages, including a Context-specific message when Immich's machine-learning service cannot be reached (Retry keeps the Search Mode).
  - Verified against a local Immich 3.4.1 server (see the application map): Context as the default Search Mode, the structured `filter`, the date, Rating, case-insensitive "contains" and visibility behaviour, `personIds` "all" (from the server code) and the Archived Assets option. Not yet verified: that the Tag filter's `tagIds` "all" means every chosen Tag on a live server (the test library had no Tags), whether a child Tag counts for its parent, the exact 3.2 cut-off (no 3.2 server was available), case and whitespace of camera and Location values against the suggestions, Rating on rated Remote Assets, Unfiled Assets on filed Remote Assets, matching of literal `%`, `_` and backslash in names, OCR matching, and whether a smart search filters before ranking (read from the server code, not observed).
- **Archive view**:
  - Adds an Archive entry after Tags (and before Trash) that shows your archived photos and videos in the shared timeline with scrubber, lightbox, thumbnail cache, favorite, download and add-to-album actions.
  - Read-only: Lymic never archives or unarchives assets. Needs the `asset.read` API key permission.
  - Includes loading, empty, error and offline states in all supported languages.
- **Trash view and Restore**:
  - Adds a Trash entry after Archive that shows the photos and videos in your Immich trash in the shared timeline with scrubber, lightbox and thumbnail cache, plus download.
  - Restore trashed items from the lightbox or with multi-selection, without a confirmation; restored items leave the view and return to your Immich library, and show up in Photos the next time you open it. Items that fail to restore stay selected so you can retry.
  - Lymic never moves assets to the trash, deletes them permanently or empties the trash.
  - Browsing needs the `asset.read` API key permission; Restore needs `asset.delete`. The trashed filter, the permission and the Restore call were verified against Immich v3.4.1 only; no minimum Immich version is claimed.
  - If one selected item can no longer be restored (for example because Immich already removed it permanently), the others are restored one by one and the failed item stays selected.
  - Includes loading, empty, error, offline and Restore messages and a retention hint in all supported languages.

### Changed
- **Sidebar navigation order and grouping**:
  - Reorders the main navigation entries into three spaced sections: library views (Photos, Explore, Map, People, Favorites, Albums, Tags, Archive, Trash), synchronization & logs, and settings & info.
- **Search filter controls**:
  - Replaces the stacked search filter panel with a compact filter chip row and a single open filter editor.
- **Backend architecture and documentation**:
  - Consolidates the Immich session layer with credential-free error redaction, unifies sync/watched-folder/removable-volume lifecycles, and verifies README API key scopes against Immich v3.4.1.

### Fixed
- **Archived items in Photos and Favorites**:
  - The Photos and Favorites views no longer show archived photos and videos, as in Immich's web app; they appear only in the Archive view. Checked against Immich 3.4.1 for Photos; the Favorites filter combination was not observed live.
- **Files whose copy is in the Immich trash**:
  - Synchronization still treats a local file whose copy is in the Immich trash as synchronized and never uploads it again or restores it, but the activity log now shows a warning that the file is in the Immich trash, so you can restore it in the Trash view. Such a file is still added to its folder's Target Album where Immich allows it. Checked against Immich v3.4.1 for the bulk check and the checksum lookup; adding a trashed item to an album was not verified live.

## [0.25.0] - 2026-11-13

### Added
- **Interactive clustered map browsing**:
  - Adds a Map view powered by MapLibre GL with clustered markers for geotagged Immich assets.
  - Supports browsing complete map cluster collections and location results with shared lightbox previewing.
  - Preserves map session state across refresh navigation and enables trackpad pinch zoom.
  - Adds local map fixture server and distinct map profiling workloads for verification.
- **Lightbox asset actions and details**:
  - Displays asset metadata and details directly inside the shared lightbox.
  - Adds favorite toggling, original asset downloading, and album assignment from the lightbox.
  - Extracts a reusable shared lightbox component from the timeline.
- **Timeline multi-selection actions**:
  - Adds multi-selection mode in the timeline with batch download support for selected assets.
- **Documentation**:
  - Updates `GLOSSARY.md` with download and favorite definitions, adds Microsoft Store badge to `README.md`, and refreshes OpenWiki docs.

### Fixed
- **Map and lightbox resilience**:
  - Handles malformed map coordinates gracefully and improves map viewing and localization.
  - Preserves partial or failed download safety on stream failure and hardens lightbox favorite navigation state and asset details.

## [0.24.0] - 2026-11-08

### Added
- **Photo and video timeline**:
  - Adds a dedicated timeline view grouping media into responsive month-based columnar buckets.
  - Implements a responsive masonry layout for photos and videos with dynamic column sizing.
  - Integrates an interactive date scrubber for rapid navigation across timeline months with throttling and spacing.
  - Introduces a media lightbox modal supporting full-screen preview, image pan/zoom, and HTML5 video playback with millisecond-precision durations.
  - Registers custom URI schemes (`lymic-thumb:` and `lymic-asset:`) for secure, sandboxed asset and thumbnail streaming into WebView2 and WebKit webviews.
  - Establishes a multi-tier local thumbnail and asset cache with offline fallback and background cache refreshes that never block user browsing.
- **Recognized people discovery**:
  - Adds a dedicated People view displaying faces recognized by the Immich server.
  - Implements lazy loading and incremental pagination for browsing large person libraries.
  - Caches person thumbnails with versioned cache keys tied to thumbnail paths to prevent stale facial avatars.
  - Adds person-filtered timeline browsing, enabling direct navigation from a person's avatar to their photos and videos.
- **Album catalogue and album timeline**:
  - Adds an Album Catalogue view displaying accessible albums with cover thumbnails, titles, asset counts, and shared album indicators.
  - Integrates an album-specific timeline view grouping album media by local capture month into the shared timeline component.
  - Supports opening any accessible album in the timeline with seamless return navigation to the album catalogue.
  - Implements dedicated album caching and thumbnail loading with support for custom thumbnail protocols.
- **Release packaging and distribution**:
  - Adds Arch Linux AUR package (`lymic-bin`) support and automated release synchronization workflow.
  - Adds macOS Homebrew Cask automation script, workflow, and documentation.
- **Architecture and domain documentation**:
  - Records ADR-0006 for album timeline data sources and updates domain glossary.

### Fixed
- **Timeline protocol and cache resilience**:
  - Hardens custom URI schemes against invalid host lookups and WebView2 quirks.
  - Resolves authorization header propagation and cache isolation across server switches.
  - Fixes timeline refresh generation races so older fetch cycles cannot overwrite newer timeline state.

## [0.23.1] - 2026-11-05

### Fixed
- **Microsoft Store MSIX packaged startup and frontend delivery**:
  - Enables `custom-protocol` feature for Tauri in `src-tauri/Cargo.toml` so standalone release builds embed frontend assets and resolve `tauri.localhost` rather than defaulting to development `devUrl`.
  - Targets the dedicated Store binary (`lymic-desktop.exe`) in MSIX packaging scripts and release workflows.
  - Adds `internetClient` and `privateNetworkClientServer` capabilities to `AppxManifest.template.xml`.

## [0.23.0] - 2026-11-04

### Added
- **Canonical Snap Store distribution**:
  - Packages Lymic for Linux via Canonical Snap Store (`lymic`) under strict confinement using `core22` and the GNOME extension.
  - Declares interface plugs for network access, home directory access, external/removable storage, and password manager services (Secret Service API).
  - Configures WebKitGTK 4.1 layout bindings to prevent sandboxed runtime crashes.
  - Integrates automated Snapcraft configuration validation in TypeScript tests and PowerShell scripts.
  - Automates Snap package building, testing, and store publishing in GitHub Actions release workflow.
- **Product showcase and landing page**:
  - Adds responsive web landing page presenting key features, screenshots, system requirements, and platform download options for Windows and Linux.
  - Includes structured SEO metadata and FAQ schema.

### Changed
- **Modular architecture and desktop adapter separation**:
  - Splits the typed `DesktopAdapter` into dedicated domain adapters (`AuthAdapter`, `FoldersAdapter`, `SyncAdapter`, `SettingsAdapter`, `LoggingAdapter`, `UpdaterAdapter`).
  - Routes all Tauri plugins through desktop adapter seams for clean testing and boundary isolation.
  - Decouples Watched Folder registration behind a dedicated `WatchedFolderRegistration` application module.
  - Separates active synchronization status cards from Watched Folder management in the UI.
  - Decomposes synchronization processor stages and clarifies stage outcome contracts (`Completed`, `Failed`, `Cancelled`, `Skipped`).
  - Cleans up unused backend helpers, legacy font assets, obsolete CSS selectors, and unused locale keys.

### Fixed
- **Removable media and remount recovery**:
  - Preserves sync progress and restarts failed sync jobs automatically upon removable volume reconnection.
  - Improves removable volume listener concurrency and guards volume event subscriptions.
  - Resolves Escape key handling on removable volume prompt dialogs.
- **Database integrity and queue performance**:
  - Bounds durable queue windows and optimizes queue sequence allocation and indexing.
  - Ensures folder settings and queue records survive database migrations and salvages.
  - Safely discards SQLite connections when foreign key restoration fails.
- **Synchronization and IPC stability**:
  - Throttles progress IPC event emissions to reduce UI update pressure during rapid file transfers.
  - Isolates folder cancellations during active synchronization to avoid aborting unaffected folders.
  - Prevents race conditions during synchronization pause, queue drain, and runner handoff.
  - Unifies error reporting across sync runners and surfaces clear error states in the frontend.
  - Normalizes and validates Immich path segments and timestamps (h23 format).
- **User interface and accessibility**:
  - Enhances modal dialog accessibility with proper focus trapping and ARIA attributes.
  - Retains folder exclusion rule drafts when saving fails.
  - Redacts sensitive credentials from UI error and retry logs.
  - Resets frontend user session state completely upon logout.
- **Store certification & security dependencies**:
  - Aligns Microsoft Store MSIX manifest by removing redundant `broadFileSystemAccess` capability.
  - Updates `zip` crate to 9.3.0 and `tauri-plugin-updater` to 2.14.1 (mitigating CVE-2026-115904, CVE-2026-115905, CVE-2026-115906).
  - Updates `rustls` to 0.23.46 and overrides `esbuild` for `svelte-i18n` security advisories.

## [0.22.0] - 2026-10-25

### Added
- **Microsoft Store distribution and MSIX packaging**:
  - Adds build-time release-channel selection (`LYMIC_RELEASE_CHANNEL=store` or `github`).
  - Completely omits and disables in-app update checks, dialogues, and GitHub updater calls when running in Microsoft Store mode.
  - Adds automated packaging script producing Windows x64 MSIX packages with the reserved Store identity (`xXRoxXeRXx.Lymic`) via Windows SDK `makeappx.exe`.
  - Adds manifest and package integrity validator ensuring identity, architecture, version, and restricted capabilities (`runFullTrust`, `broadFileSystemAccess`) match requirements.
  - Extends GitHub Actions release workflow to build, package, validate, and attach the Store MSIX package alongside existing GitHub NSIS installers.
  - Deploys public privacy and support pages on GitHub Pages (`https://xxroxxerxx.github.io/lymic/privacy/` and `https://xxroxxerxx.github.io/lymic/support/`).
  - Documents localized German and English Microsoft Store listing metadata, screenshot assets, and Partner Center capability justification.

### Fixed
- **Sync cancellation responsiveness**:
  - Prioritizes cancellation tokens in sync processor `await_or_cancellation` select branch to prevent race conditions during immediate aborts.

## [0.21.0] - 2026-10-18

### Added
- **Immich user profile avatar**:
  - Displays the authenticated user's profile avatar in the sidebar.
  - Caches user avatars locally in the application data directory with isolated namespaces per user and server.
  - Cleans up cached avatar files on logout and falls back gracefully to the standard user icon when no avatar is set, during loading errors, or when rate-limited.
- **Typed desktop adapter**:
  - Introduces a centralized, typed `DesktopAdapter` interface and composition root in the frontend to decouple controllers and UI components from direct Tauri invoke calls, improving testability and code organization.

### Changed
- **Synchronization service architecture**:
  - Encapsulates sync coordination and lifecycle management into an isolated `SynchronizationService` in the Rust core, keeping Tauri command adapters thin.
  - Extracts per-run processing (`ProcessorRunner`) and standardizes queue runner processor outcomes for cleaner lifecycle handling and resilient queue progression.
  - Aligns lifecycle state transitions and prevents regressions when stopping, pausing, or canceling synchronizations.

## [0.20.0] - 2026-10-16

### Added
- **Modernized sidebar navigation**:
  - Replaces top tabs with a persistent desktop sidebar providing seamless switching between Synchronization, Settings, Logs, and Info views.
  - Dedicated full-page view for activity logs with filtering and clearing controls.
  - Dedicated Info view displaying application version, repository links, and issue tracker shortcuts.
- **External link browser opening**:
  - Integrates `tauri-plugin-opener` to open documentation, repository, and issue tracker links directly in the system's default browser.

### Changed
- **Unified desktop styling and design overhaul**:
  - Restyled login screen with clear input borders, field icons, and toggleable password/token visibility.
  - Redesigned target album selection modal, update notification dialog, removable volume setup prompt, and failed syncs modal with cohesive rounded containers, backdrop blur, and modern typography.
  - Renamed Dashboard view to Synchronization view and simplified the active synchronization status card layout.
  - Reorganized Settings view with account and logout controls positioned at the bottom, and widened the parallel upload selector to prevent chevron overlap.
  - Added localized text labels to folder action buttons.

### Fixed
- **Watched folder removal confirmation**:
  - Requires explicit user confirmation before removing watched folders to prevent accidental unwatching or transfer cancellations.

## [0.19.1] - 2026-10-15

### Fixed
- **Linux and macOS build compilation**:
  - Allow dead code on `VolumeEvent` variants on platforms where removable media monitors are currently stubbed.
  - Fix Clippy unit struct instantiation for macOS and Linux removable media monitors.

## [0.19.0] - 2026-10-15

### Added
- **Removable media support for watched folders**:
  - Discovers removable volumes such as SD cards and USB drives across Windows, macOS, and Linux, and notifies users when new media is inserted.
  - Adds a first-time setup prompt to configure removable storage as a watched folder with optional target album selection.
  - Recognizes remounted media by volume UUID/label and automatically remaps watched folder paths when drive letters or mount points change.
  - Adds resilient disconnection handling: pauses active uploads without corrupting sync state or marking missing files as deleted, and resumes pending items when the volume reconnects.
  - Automatically identifies and binds removable volumes when adding folders manually.
- **Target album assignment for watched folders**:
  - Allows watched folders to be mapped to an Immich target album so newly uploaded assets and server duplicates are automatically added to the selected album.
  - Enables creating new Immich albums directly within the folder setup dialog.
  - Displays assigned target album names in the watched folders list.
- **Shared locale catalog**:
  - Centralizes supported locale definitions and metadata into a shared catalog used across the frontend.

### Fixed
- **Update dialog positioning**:
  - Centers the update notification dialog on screen.
- **Album assignment error handling**:
  - Finalizes album assignment failures cleanly without silent fallbacks or orphaned queue records.
- **SQL path prefix matching**:
  - Hardens path prefix queries against substring collisions between sibling directory names.

## [0.18.0] - 2026-10-13

### Added
- **Multi-language internationalization (i18n)**:
  - Expands language support from English and German to 10 languages, adding Arabic, Bengali, French, Hindi, Portuguese, Russian, Spanish, and Simplified Chinese.
  - Fully localizes activity logs, tray menus, and backend system notifications across all supported languages.
- **Cloudflare Access service token support**:
  - Adds optional Cloudflare Access authentication (`CF-Access-Client-Id` and `CF-Access-Client-Secret`) headers for environments behind Cloudflare Zero Trust tunnels.
- **Loopback and local HTTP login**:
  - Allows opt-in connection to local unencrypted HTTP instances on localhost and private loopback addresses with explicit confirmation.
- **API key guidance dialog**:
  - Adds an in-app help modal on the login screen guiding users through creating and copying Immich API keys.

### Fixed
- **Database migration checksum recovery**:
  - Automatically heals and rebuilds corrupted or mismatched migration state while preserving watched folder configurations.
- **Interactive UI controls and layout**:
  - Organizes advanced login options into dedicated collapsible controls.
  - Ensures correct pointer cursor display and focus indicators on interactive buttons, selects, and dialog toggles.
  - Constrains the autostart toggle thumb within bounds.

## [0.17.0] - 2026-10-11

### Added
- **Dedicated page controllers**:
  - Decomposes the frontend into modular controllers (`auth`, `sync`, `preferences`, `update`, and `feedback`) with unit test coverage.

### Fixed
- **Atomic upload state reconciliation**:
  - Updates media unit state and sync item records atomically in a single database transaction upon upload completion.
- **Audit memory bounds**:
  - Bounds the in-memory audit queue with item and byte limits to prevent excessive memory usage under high event volume.
- **Ambiguous watcher event reconciliation**:
  - Recognizes ambiguous filesystem watcher events and triggers directory rescans instead of queueing unverified events.
- **Immich response error propagation**:
  - Correctly surfaces network failures and truncated error bodies during Immich API requests.
- **XMP sidecar directory caching**:
  - Caches directory scans to avoid redundant disk reads when discovering companion sidecars.
- **Database facade encapsulation**:
  - Narrows internal module re-exports to enforce clean architectural boundaries.
- **NSIS installer branding**:
  - Configures the custom application icon for the Windows NSIS installer.

## [0.16.5] - 2026-10-11

### Fixed
- **Login-screen startup deadlock**:
  - Releases the locale mutex before refreshing localized tray labels, preventing a non-reentrant lock from blocking the WebView during startup.

## [0.16.4] - 2026-10-11

### Changed
- **WebView startup diagnostics**:
  - Records secrets-free audit phases for each initial frontend operation, including update, authentication, autostart, and listener setup.

## [0.16.3] - 2026-10-11

### Fixed
- **Release pipeline lint failure**:
  - Uses `inspect_err` for tray setup diagnostics so the Rust Clippy check passes with warnings denied.

## [0.16.2] - 2026-10-11

### Fixed
- **Windows startup hang**:
  - Schedules main-window display on the Tauri event loop instead of calling native window APIs during setup.
  - Adds tray, event-loop, and window-display audit phases to precisely diagnose any remaining startup stalls.

## [0.16.1] - 2026-10-11

### Fixed
- **Deferred startup window display**:
  - Defers revealing the main window until database initialization, background recovery, and system tray setup complete successfully.
- **Startup phase diagnostics**:
  - Records granular audit events across startup phases to trace initialization progress and diagnose startup failures.

## [0.16.0] - 2026-10-10

### Added
- **Tray pause and resume controls**:
  - Allows pausing and resuming active synchronizations directly from the system tray menu.

### Changed
- **Compact tray transfer status**:
  - Formats the tray tooltip to present remaining item count, transferred size, upload speed, and ETA in a compact single line.

### Fixed
- **Payload-scaled upload timeouts**:
  - Dynamically scales HTTP upload timeouts based on file size to prevent timeouts on large media files or slower connections.
- **Silent autostart launch**:
  - Launches minimized to the system tray on system autostart for authenticated users without showing the main window upfront.
- **Queue state synchronization**:
  - Keeps tray actions synchronized with queue state and prevents redundant or conflicting sync triggers while paused.

## [0.15.0] - 2026-10-10

### Added
- **Signed in-app updates**:
  - Checks GitHub Releases silently at startup and manually from Settings.
  - Shows release notes and download progress before an explicitly confirmed install and restart.
  - Blocks update installation while synchronization is running or paused.
  - Produces signed updater artifacts and update metadata for published GitHub releases.

## [0.14.0] - 2026-10-10

### Added
- **Sync transfer speed and ETA statistics**:
  - Calculates real-time upload speed and remaining time estimation during active synchronizations, displayed both on the dashboard and in the system tray tooltip.

### Changed
- **Quieter activity logging**:
  - Removed redundant pipeline initialization messages from the UI activity log during sync execution.

### Fixed
- **Sync cancellation on folder removal**:
  - Cancels active and scheduled sync runs and removes queued assets when a watched folder is removed from configuration.
- **Hidden file and directory skipping**:
  - Automatically filters out dot-directories, dotfiles, and Windows hidden-attribute files or folders during filesystem scanning.
- **Pre-epoch file modification timestamp caching**:
  - Correctly preserves negative UNIX epoch timestamps in the hash cache for photos with metadata dated prior to 1970.
- **Detailed network error cause reporting**:
  - Preserves underlying network and HTTP error details during Immich server connectivity checks and media uploads.
- **Dynamic bundled app version display**:
  - Retrieves and displays the runtime application version in the UI footer using the Tauri API.

## [0.13.0] - 2026-10-06

### Added
- **Byte-level sync progress tracking**:
  - Tracks synchronization progress across queue blocks based on total and completed bytes (`totalBytes`, `completedBytes`), providing accurate byte-weighted progress calculations in both the backend coordinator and the frontend dashboard.
- **XMP sidecar naming variant discovery**:
  - Automatically identifies sidecar metadata files using both stem-based (`photo.xmp`) and appended (`photo.jpg.xmp`) naming conventions, including case-insensitive matching on non-Windows platforms.

### Changed
- **Modular Svelte UI architecture**:
  - Decomposed the monolithic main page into modular Svelte components (`DashboardView`, `FolderList`, `ActivityLog`, `SettingsView`, `LoginView`, `FailedSyncsModal`) with shared TypeScript types and dedicated unit tests.
- **Pausable sync queue processing windows**:
  - Bounded sync execution into small, inspectable batch windows, allowing responsive pause and resume operations without stalling active thread pools or corrupting queue checkpoints.
- **Upload pipeline hash caching**:
  - Reuses cached file hashes from the local database during queue execution to avoid redundant re-hashing of unchanged media files.
- **Typed frontend activity log events**:
  - Replaced unstructured log strings with typed, structured event payloads (`UiLogEvent`) for clearer auditability and consistent UI rendering.

### Fixed
- **NAS and system metadata exclusion during folder scans**:
  - Excludes Synology and NAS metadata directories (`@eaDir`, `@SynoResource`, `#recycle`) as well as hidden dot-directories from media scans to prevent unwanted files and phantom sync errors.
- **Automatic removal of missing files on retry**:
  - Cleanly discards queue entries for files that no longer exist on disk when retrying failed synchronizations instead of triggering repeated errors.

## [0.12.0] - 2026-10-04

### Fixed
- **Immich bulk check payload bounding**:
  - Limited the chunk size for batch duplicate checks to 100 units (`BULK_CHECK_CHUNK_SIZE`), ensuring requests stay within Immich server body size limits and preventing bulk sync errors during large synchronizations.
- **Unix platform test compatibility**:
  - Corrected database file lock simulation in unit tests on Unix environments by toggling permissions rather than relying on Windows-exclusive share locks.
- **macOS system tray compiler warning**:
  - Eliminated unused variable warning for the system tray handle on macOS targets.

## [0.11.0] - 2026-10-04

### Added
- **Pausable persistent sync queue**:
  - SQLite-backed sync queue (`sync_queue`) that preserves sync state across app restarts.
  - Ability to pause and resume ongoing synchronizations directly from the UI.
  - Automatically recovers interrupted or running sync queues as paused upon startup.
- **Configurable upload parallelism**:
  - Configurable worker count (1 to 10 concurrent uploads, default: 3) in Settings.
  - Preferences persisted in the local database (`app_settings`).
- **Live Photo and Motion Photo pair uploads**:
  - Automatic detection and pairing of photo assets with corresponding motion video clips (e.g. `.heic`/`.jpg` with `.mov`).
  - Multipart upload streaming both image and live photo video parts to Immich in a single operation.
- **Dark mode theme preferences**:
  - Support for System, Light, and Dark themes selectable in Settings.
  - Theme preference saved to local storage with smooth transitions.
- **Database auto-recovery and quarantine**:
  - Automatic detection of SQLite database corruption via `quick_check` and error codes.
  - Quarantines corrupted database files (`.db`, `.db-wal`, `.db-shm`) into timestamped backups.
  - Automatically salvages watched folders before database recreation.
  - Emits desktop notifications, audit log records, and startup notifications in the UI.
- **Detailed sync retry and failure inspectability**:
  - Records granular failure reasons for failed uploads (`sync_failure_reason`).
  - UI modal listing failed sync items with reasons and retry capability.
- **Expanded media format support**:
  - Recognizes all asset file extensions supported by Immich (including RAW formats, DNG, WebP, MP4, MKV, etc.).
- **User profile display in settings**:
  - Displays currently authenticated Immich user details fetched via `/api/users/me`.
- **Security & UX improvements**:
  - Confirmation dialog before user logout.
  - Disables sync actions when no folders are selected or watched.
  - Prevents default browser context menus and web interaction defaults (drag & drop into window).
  - Version label in the global footer.

### Changed
- **Modularized Tauri backend**:
  - Reorganized Rust codebase into clean modules (`api`, `auth`, `config`, `db`, `media`, `sync`, `watcher`).
  - Decoupled sync pipeline coordination, media scanning, and watcher callbacks.
- **Documentation**:
  - Added comprehensive project architecture and operations guide in `docs/README.md`.

## [0.10.0] - 2026-10-04

### Added
- **Structured audit logging**:
  - Local, privacy-conscious audit logs for administrative and security-relevant actions with automated rotation.
- **Login verification**:
  - Validates server URL and API key using the authenticated current user endpoint (`/api/users/me`).

### Fixed
- Fixed build warnings related to system tray menu construction on macOS.

### CI/CD
- Upgraded CI workflows to `actions/checkout@v5` and `actions/setup-node@v5`.

## [0.9.0] - 2026-10-03

### Added
- **SQLite migrations**:
  - Schema migrations and connection pool settings for SQLite.
- **XMP sidecar streaming**:
  - Streaming and size limits for sidecar files during upload.

### Fixed
- Fixed race conditions and watcher event overflow handling during directory scans.
- Hardened error propagation across sync and account actions.
- Deduplicated overlapping watched folders.
- Enforced secure HTTPS protocol for Immich server URLs.

### Changed
- Updated dependencies to SvelteKit 3 and Node.js 22 in CI pipelines.
- Hardened Content Security Policy (CSP) and Tauri capabilities.

## [0.8.0] - 2026-04-25

### Added
- Initial release of Lymic desktop sync client for Immich.
- Automated filesystem watcher for local media folders.
- Fast duplicate detection via SHA-1 file hashing.
- Background system tray support.
- Multi-language UI (German and English).
