## Eclipse v1.3.0

### Built-In Tag & Playlist Editors
- **Lofty Track Tag & Cover Editor**: Right-click any local track and choose **Edit tags...** to update track title, artist, and embedded front cover art (`Keep`, `Replace`, or `Remove`), including safe save/reload handling on Windows when editing the currently playing track and immediate library/queue/art cache updates.
- **Custom Playlist Names & Cover Art**: Rename playlists and set or remove custom cover images stored under `%APPDATA%\Eclipse\playlist_covers\`, rendered in playlist hero headers and sidebar thumbnails.

### Customizable Global Keyboard Shortcuts
- **Settings -> Shortcuts**: Rebind all 17 global shortcuts with click-to-capture, modifier-first precedence, inline conflict resolution (**Swap** / **Reassign** / **Dismiss**), **Unbind**, per-row **Reset**, **Reset All Defaults**, and automatic suppression while typing or interacting with modals.

### CLI Mode & Draggable Overlay PNG Upgrade
- **Minimalist Style Popover & Contrast Polish**: Redesigned the CLI Mode **Style** popover (`Backdrop` / `Palette` / `Layout`), removed the redundant CLI header gradient and chrome, added luminance-aware contrast across accent buttons and active download-format pills (`M4A` / `MP3`), and fixed lyric opacity falloff.
- **Free-Drag & Corner-Resizable Overlay PNG**: Drag the overlay image anywhere on the CLI canvas and resize it from its top-right corner grip while **Style -> Backdrop** is open (without dismissing the popover), snap back to `Left` / `Center` / `Right` presets or run `overlay reset`, stay 100% click-through when the popover is closed, and preserve normalized coordinates across window resizes.

### Album Art Pipeline Overhaul
- **Faster Thumbnail Loading**: Switched track tables and grids to visible-row virtualized art requests with latest-first (LIFO) decode scheduling, resized on-disk thumbnail caching, and fixes for permanently stuck `Loading` placeholders.
