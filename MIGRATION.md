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
  substrate of the SDK.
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
| Office | implemented display | Word/ODT/RTF, xlsx/xlsm/ods, pptx/ppt via engine display crates (CraftLibs), read-only notice, page rendering/navigation/zoom/two-page/search where text boxes exist |
| Text / Markdown / HTML | implemented | native Rust readers, readable text stage; find bar selects matches |
| CSV / TSV | implemented | RFC 4180 parser, read-only grid, limits 128 MiB / 200k rows / 1024 columns |
| EPUB | implemented basic | ZIP + XML spine parser, chapters, chapter navigation, text stage, find bar |
| Printing | implemented basic | GTK print operation for current image/page (print dialog/CUPS backend) |
| Video | open | honest notice; playback needs a GStreamer or ffmpeg frame pipeline |
| Animated GIF playback | open | first frame decodes; frame playback and pause/frame counter still to port |
| Tabs/session restore | open | single-document window; recent/session/tab model still to port |
| Menus/i18n/global app menu | open | top bar/HUD only; in-window menu, translations and D-Bus global menu still to port |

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
