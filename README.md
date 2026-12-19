# Viewer (`finn-viewer`)

Standalone FinnOS glass image viewer built on `finn-ui` (`GlassWindow`, `WindowControlsPill`, `finn_ui::media`, `finn_ui::spring`, live dark/light + accent + reduced-motion updates) and `gtk 0.18`.

## Features

- `900×600` edge-to-edge `GlassWindow` (`r=12`) with floating frosted top bar and floating bottom HUD pill
- Pure-Rust in-process decoding for SVG, SVGZ, PNG, JPEG, WebP, GIF, BMP, and TIFF via `finn_ui::media` (zero `glycin` subprocesses)
- Spring-animated zoom (`Fit`, `100%`, `−`, `+`, mouse wheel), drag-to-pan, 90° rotation left/right, horizontal/vertical flip, reset view, and toggleable Info card with metadata and quick actions
- Slideshow for image folders (4 seconds per sibling, fullscreen, Space pauses, Escape stops)
- Presentation mode for slides (F5 or Present button): full-screen slide, click/arrow navigation, slide counter and animated fade/slide transitions
- Copy image to clipboard and keyboard shortcuts for zoom, fit, rotation, flips, info and fullscreen
- Automatic directory sibling discovery for Prev/Next image browsing
- Document engine bridge: PDF and Word/ODT/RTF, xlsx/ods, pptx/ppt pages rendered through `finn-doc-engine` with the existing Rust CraftLibs stack (display-only Office, full PDF working-copy tools: annotations, pages, forms, metadata, watermark, redaction, compress, protected copy, extract/merge, undo/redo, save copy)
- Native Rust readers for text, Markdown, HTML, CSV/TSV and EPUB; image editing filters, crop, paint and export; drag-and-drop open; search, text selection and printing
- Video playback through ffmpeg/ffplay with a dark cinematic stage and bottom transport dock; animated GIF playback; multi-tab session restore; overflow menu; reading size/paper settings; image resize/quality export and image-to-PDF
- Redesigned UI following `Viewer.pen`: 48 px glass topbar with grouped pills, conditional tab strip, 248 px rail only for structured documents, bottom photo gallery strip with selection ring and on-image arrows, docked 308 px inspector
- Migration plan and remaining gaps: see [MIGRATION.md](MIGRATION.md)

## Build & Test

```sh
cargo test --manifest-path Cargo.toml
cargo build --release
```
