# Rust migration plan for Viewer-Neu

Finn-Viewer is the future home of the Viewer. The Qt/QML Viewer-Neu remains the
feature reference; the Rust implementation uses the new glass layout and the
existing Rust document engine (PdfCraft, WordCraft, DeckCraft, craft-xlsx,
craft-ods) as backend. Feature parity comes first, UI polish and the remaining
Qt-only pieces follow.

## Architecture

- **Frontend:** Rust, GTK 3 via `finn-ui` (`GlassWindow`, Cairo stage, CSS
  tokens, `SpringController`, in-process `resvg`/`image` decoding). The glass
  components and layout belong to FinnUI; GTK is the current window/widget
  substrate of the SDK. Layout and visual decisions follow
  `viewer-redesign/Viewer.pen` and its README/previews (48 px glass topbar,
  grouped pills, conditional tabs, structured-document rail, bottom image
  gallery strip, docked tools/reading panels, dark video stage).
- **Document backend:** the existing `finn-doc-engine` daemon with CraftLibs
  is spawned per document and spoken to over its JSON-line Unix socket.
  `FINN_DOC_ENGINE` selects the binary; default `/usr/local/bin/finn-doc-engine`.
  Nothing links engine code; Office stays read-only; `doc.print` stays
  unsupported.
- **Viewer modules:** `engine.rs` (client), `document.rs` (routing),
  `content.rs` (text/Markdown/HTML/CSV/EPUB), `image_edit.rs` (filters, crop,
  paint, export), `view_math.rs` (zoom/pan/gallery), `app.rs` (glass window,
  sidebar, PDF tools panel, HUD).

## Feature status

| Area | State in Rust | Notes |
|---|---|---|
| Images | implemented | PNG/JPEG/WebP/GIF/BMP/TIFF/SVG/SVGZ, gallery rail, prev/next, zoom/pan/rotate/flip, reset view, info card, copy image, slideshow, drag and drop, crop, paint layer, brightness/contrast/saturation/sharpness/shadows filters, export copy (PNG/JPEG/WebP/BMP/TIFF) with view transforms, printing |
| PDF reading | implemented | rendered pages from `finn-doc-engine`, fit/zoom/actual size, page jump, one and two-page spread, page thumbnails, search with hit navigation, drag text selection and copy, info card metadata, password prompt |
| PDF editing | implemented tools | working copy via engine: highlight/underline/strikeout, note, text box, ink, rectangle/ellipse/line/arrow, drawn signature, delete annotation, undo/redo, rotate/delete/move/swap/insert blank/insert pages/extract pages, page numbers, crop box, metadata, watermark, compress copy, protected copy, merge PDFs, redaction marks/apply, form fill/reset, save copy (never overwrites the opened file) |
| Office | implemented display | Word/ODT/RTF, xlsx/xlsm/ods, pptx/ppt via engine display crates (CraftLibs), read-only notice, page rendering/navigation/zoom/two-page/search where text boxes exist; ODP/FODP via native ODF XML slide fallback; presentations have a hideable-controls full-screen Present mode (F5, corner navigation arrows, slide counter, no synthetic transitions); object-level PowerPoint animation timelines are not exported because `deckcraft-anim` is not in the CraftLibs allowlist |
| Text / Markdown / HTML | implemented | native Rust readers, open-book Reader Mode with Layout Book/Single/Scroll, Size, Margins, text-size stepper and paper swatches; find bar selects matches |
| CSV / TSV | implemented | RFC 4180 parser, read-only grid, limits 128 MiB / 200k rows / 1024 columns |
| EPUB | implemented | ZIP + XML spine parser, chapters, chapter navigation, open-book Reader Mode with Reading settings, find bar |
| Printing | implemented basic | GTK print operation for current image/page (print dialog/CUPS backend) |
| Video | implemented | ffmpeg/ffprobe frame playback on dark stage, bottom transport dock (play/pause, skip, seek, time, audio via ffplay, mute, loop, fullscreen), frame save, playback speed 0.5x to 2x, audio track selection when multiple streams exist, embedded and sidecar SRT/VTT subtitles |
| Animated GIF playback | implemented | frame decoding in Rust, timed playback, Space pause, frame controls in the image inspector, frame counter in metadata |
| Tabs/session restore | implemented | conditional 36 px tab strip, close/switch tabs, dirty-PDF discard guard, session restore of tab paths |
| Menus/global app menu | implemented | right-aligned overflow menu; com.canonical.dbusmenu export on the session bus at /MenuBar (`org.finn.Viewer`) and `FINN_GLOBAL_MENU=0` disable; no in-window menu bar is rendered; translations remain open |
| Design system | implemented from Viewer.pen | 48 px glass topbar with grouped page/zoom pills, 248 px rail only for structured docs, image gallery strip with blue selection ring and on-image prev/next, docked 308 px tools/reading panels, reading settings (size/paper), light/dark tokens from UI redesign; glass sidebars/tools and translucent topbar use FinnUI GlassWindow/GlassSidebar surfaces with compositor backdrop blur on FinnOS (tint alpha 0.45) |
| Image export extras | implemented | resize width/height, JPEG/WebP quality, image-to-PDF export |

## Runtime

```sh
export FINN_DOC_ENGINE=/path/to/finn-doc-engine
cargo run --locked -- /path/to/document.pdf
```

Engine-backed tests run when `FINN_TEST_PDF` points at a sample PDF and the
engine binary exists:

```sh
FINN_TEST_PDF=/path/sample.pdf cargo test --locked engine_roundtrip
```
