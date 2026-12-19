//! Viewer application: one frosted glass window with the Finn-Viewer layout
//! (floating top bar, edge-to-edge stage, bottom HUD pill, Info card) extended
//! with a glass page/gallery rail and a PDF tools panel. Documents are rendered
//! by the existing Rust engine daemon; CraftLibs stay in that backend.

use crate::content::{self, Chapter, CsvTable};
use crate::document::DocumentKind;
use crate::engine::{
    as_bool_dirty, redo_label, undo_label, EngineClient, TextBox, TextResult,
};
use crate::image_edit::{
    self, burn_strokes, save_image_copy, ImageEdit, PaintStroke,
};
use crate::view_math::{
    clamp_pan, clamp_zoom, collect_neighbors, fit_scale, format_bytes, step_index,
};
use finn_ui::{
    glass::{rounded_rect_path, GlassSidebar, GlassWindow, WindowControlsPill},
    gtk::{
        prelude::{CellLayoutExt, GtkListStoreExtManual},
        self, gdk, glib, prelude::*, Align, Box, Button, CellRendererText, ColorButton,
        ComboBoxText, Dialog, DrawingArea, Entry, FileChooserAction, FileChooserDialog,
        FileFilter, Label, ListStore, MessageDialog, MessageType, Orientation, Overlay,
        ResponseType, Scale, ScrolledWindow, TextView, TreeView, TreeViewColumn,
    },
    media, preferences,
    spring::{Spring, SpringController},
    style,
};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    f64::consts::FRAC_PI_2,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

const SIDEBAR_WIDTH: i32 = 224;
const TOOLS_WIDTH: i32 = 308;
const HUD_HEIGHT: f64 = 62.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfTool {
    Select,
    Highlight,
    Underline,
    Strikeout,
    Note,
    TextBox,
    Ink,
    Rect,
    Oval,
    Line,
    Arrow,
    Redact,
    Signature,
}

impl PdfTool {
    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select text",
            Self::Highlight => "Highlight",
            Self::Underline => "Underline",
            Self::Strikeout => "Strike out",
            Self::Note => "Note",
            Self::TextBox => "Text box",
            Self::Ink => "Ink pen",
            Self::Rect => "Rectangle",
            Self::Oval => "Ellipse",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Redact => "Redact mark",
            Self::Signature => "Signature",
        }
    }

    pub fn all() -> [PdfTool; 13] {
        [
            Self::Select,
            Self::Highlight,
            Self::Underline,
            Self::Strikeout,
            Self::Note,
            Self::TextBox,
            Self::Ink,
            Self::Rect,
            Self::Oval,
            Self::Line,
            Self::Arrow,
            Self::Redact,
            Self::Signature,
        ]
    }
}

#[derive(Clone)]
struct SearchHit {
    page: usize,
    rect: Option<(f64, f64, f64, f64)>,
}

#[derive(Clone, Copy, Debug)]
struct PageLayout {
    page: usize,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    scale: f64,
}

struct ViewerData {
    kind: Cell<DocumentKind>,
    path: RefCell<Option<PathBuf>>,
    format_name: RefCell<String>,
    file_size: Cell<u64>,
    pixbuf: RefCell<Option<gtk::gdk_pixbuf::Pixbuf>>,
    rendered: RefCell<Option<gtk::gdk_pixbuf::Pixbuf>>,
    gallery: RefCell<Vec<PathBuf>>,
    gallery_index: Cell<usize>,
    auto_fit: Cell<bool>,
    target_zoom: Cell<f64>,
    visual_zoom: Cell<f64>,
    rotation: Cell<i32>,
    flip_h: Cell<bool>,
    flip_v: Cell<bool>,
    pan_x: Cell<f64>,
    pan_y: Cell<f64>,
    dragging: Cell<bool>,
    drag_last: Cell<(f64, f64)>,
    slideshow_active: Cell<bool>,
    slideshow_paused: Cell<bool>,
    slideshow_timer: RefCell<Option<glib::SourceId>>,
    info_was_visible: Cell<bool>,
    fullscreen: Cell<bool>,
    slideshow_was_fullscreen: Cell<bool>,
    edit: RefCell<ImageEdit>,
    crop_mode: Cell<bool>,
    crop_rect: Cell<(f32, f32, f32, f32)>,
    crop_start: Cell<Option<(f32, f32)>>,
    crop_move: Cell<bool>,
    crop_move_offset: Cell<(f32, f32)>,
    paint_mode: Cell<bool>,
    paint_color: Cell<(u8, u8, u8, u8)>,
    paint_width: Cell<f32>,
    paint_strokes: RefCell<Vec<PaintStroke>>,
    paint_current: RefCell<Vec<(f32, f32)>>,
    pages: RefCell<Vec<crate::engine::PageSize>>,
    current_page: Cell<usize>,
    two_page: Cell<bool>,
    doc_zoom: Cell<f64>,
    doc_render_scale: Cell<f64>,
    page_images: RefCell<Vec<(usize, gtk::gdk_pixbuf::Pixbuf)>>,
    page_layouts: RefCell<Vec<PageLayout>>,
    dirty: Cell<bool>,
    undo_available: Cell<bool>,
    redo_available: Cell<bool>,
    read_only: Cell<bool>,
    pdf_tool: Cell<PdfTool>,
    annotation_color: Cell<(u8, u8, u8, u8)>,
    drag_start: Cell<Option<(usize, f64, f64)>>,
    drag_current: Cell<Option<(usize, f64, f64)>>,
    ink_points: RefCell<Vec<(f64, f64)>>,
    redact_marks: RefCell<Vec<(usize, (f64, f64, f64, f64))>>,
    annotations: RefCell<Vec<Value>>,
    form_fields: RefCell<Vec<Value>>,
    page_texts: RefCell<HashMap<usize, TextResult>>,
    selected_boxes: RefCell<Vec<TextBox>>,
    selection_page: Cell<usize>,
    selection_anchor: Cell<Option<(usize, f64, f64)>>,
    selecting: Cell<bool>,
    search_query: RefCell<String>,
    search_hits: RefCell<Vec<SearchHit>>,
    search_index: Cell<isize>,
    search_open: Cell<bool>,
    search_highlight: RefCell<Option<SearchHit>>,
    chapters: RefCell<Vec<Chapter>>,
    chapter_index: Cell<usize>,
    csv: RefCell<Option<CsvTable>>,
    sidebar_visible: Cell<bool>,
    tools_visible: Cell<bool>,
    render_busy: Cell<bool>,
    render_deferred: Cell<bool>,
}

impl Default for ViewerData {
    fn default() -> Self {
        Self {
            kind: Cell::new(DocumentKind::Unsupported),
            path: RefCell::new(None),
            format_name: RefCell::new(String::new()),
            file_size: Cell::new(0),
            pixbuf: RefCell::new(None),
            rendered: RefCell::new(None),
            gallery: RefCell::new(Vec::new()),
            gallery_index: Cell::new(0),
            auto_fit: Cell::new(true),
            target_zoom: Cell::new(1.0),
            visual_zoom: Cell::new(1.0),
            rotation: Cell::new(0),
            flip_h: Cell::new(false),
            flip_v: Cell::new(false),
            pan_x: Cell::new(0.0),
            pan_y: Cell::new(0.0),
            dragging: Cell::new(false),
            drag_last: Cell::new((0.0, 0.0)),
            slideshow_active: Cell::new(false),
            slideshow_paused: Cell::new(false),
            slideshow_timer: RefCell::new(None),
            info_was_visible: Cell::new(false),
            fullscreen: Cell::new(false),
            slideshow_was_fullscreen: Cell::new(false),
            edit: RefCell::new(ImageEdit::default()),
            crop_mode: Cell::new(false),
            crop_rect: Cell::new((0.1, 0.1, 0.8, 0.8)),
            crop_start: Cell::new(None),
            crop_move: Cell::new(false),
            crop_move_offset: Cell::new((0.0, 0.0)),
            paint_mode: Cell::new(false),
            paint_color: Cell::new((228, 87, 46, 255)),
            paint_width: Cell::new(6.0),
            paint_strokes: RefCell::new(Vec::new()),
            paint_current: RefCell::new(Vec::new()),
            pages: RefCell::new(Vec::new()),
            current_page: Cell::new(0),
            two_page: Cell::new(false),
            doc_zoom: Cell::new(1.0),
            doc_render_scale: Cell::new(1.0),
            page_images: RefCell::new(Vec::new()),
            page_layouts: RefCell::new(Vec::new()),
            dirty: Cell::new(false),
            undo_available: Cell::new(false),
            redo_available: Cell::new(false),
            read_only: Cell::new(false),
            pdf_tool: Cell::new(PdfTool::Select),
            annotation_color: Cell::new((255, 209, 0, 255)),
            drag_start: Cell::new(None),
            drag_current: Cell::new(None),
            ink_points: RefCell::new(Vec::new()),
            redact_marks: RefCell::new(Vec::new()),
            annotations: RefCell::new(Vec::new()),
            form_fields: RefCell::new(Vec::new()),
            page_texts: RefCell::new(HashMap::new()),
            selected_boxes: RefCell::new(Vec::new()),
            selection_page: Cell::new(0),
            selection_anchor: Cell::new(None),
            selecting: Cell::new(false),
            search_query: RefCell::new(String::new()),
            search_hits: RefCell::new(Vec::new()),
            search_index: Cell::new(-1),
            search_open: Cell::new(false),
            search_highlight: RefCell::new(None),
            chapters: RefCell::new(Vec::new()),
            chapter_index: Cell::new(0),
            csv: RefCell::new(None),
            sidebar_visible: Cell::new(false),
            tools_visible: Cell::new(false),
            render_busy: Cell::new(false),
            render_deferred: Cell::new(false),
        }
    }
}

#[derive(Clone)]
struct AppState {
    window: gtk::Window,
    canvas: DrawingArea,
    data: Rc<ViewerData>,
    engine: Rc<RefCell<EngineClient>>,
    zoom_spring: SpringController,
    filename_lbl: Label,
    dims_lbl: Label,
    zoom_lbl: Button,
    page_entry: Entry,
    page_total: Label,
    notice_box: Box,
    notice_title: Label,
    notice_body: Label,
    notice_open: Button,
    info_card: Box,
    info_text: Label,
    info_actions: Box,
    info_actions2: Box,
    info_rot_l: Button,
    info_rot_r: Button,
    info_flip_h: Button,
    info_flip_v: Button,
    info_reset: Button,
    info_copy: Button,
    prev_btn: Button,
    next_btn: Button,
    fit_btn: Button,
    rot_l_btn: Button,
    rot_r_btn: Button,
    two_page_btn: Button,
    info_btn: Button,
    zoom_out_btn: Button,
    zoom_in_btn: Button,
    hud: Box,
    slideshow_btn: Button,
    open_btn: Button,
    save_btn: Button,
    print_btn: Button,
    tools_btn: Button,
    sidebar_btn: Button,
    edit_btn: Button,
    find_btn: Button,
    sidebar_root: Box,
    sidebar_list: Box,
    tools_scroll: ScrolledWindow,
    tools_box: Box,
    text_scroll: ScrolledWindow,
    text_view: TextView,
    csv_scroll: ScrolledWindow,
    csv_tree: TreeView,
    search_bar: Box,
    search_entry: Entry,
    search_status: Label,
    search_prev: Button,
    search_next: Button,
    search_close: Button,
}

fn hide_initially(widget: &impl IsA<gtk::Widget>) {
    widget.set_no_show_all(true);
    widget.set_visible(false);
}

fn reveal(widget: &impl IsA<gtk::Widget>) {
    widget.set_no_show_all(false);
    widget.show_all();
    widget.set_visible(true);
}

fn rgba_color(color: (u8, u8, u8, u8)) -> String {
    format!("#{:02X}{:02X}{:02X}", color.0, color.1, color.2)
}

fn rgba_from_rgba(color: &gdk::RGBA) -> (u8, u8, u8, u8) {
    (
        (color.red() * 255.0).round().clamp(0.0, 255.0) as u8,
        (color.green() * 255.0).round().clamp(0.0, 255.0) as u8,
        (color.blue() * 255.0).round().clamp(0.0, 255.0) as u8,
        (color.alpha() * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn show_message(parent: &gtk::Window, title: &str, message: &str, kind: MessageType) {
    let dialog = MessageDialog::new(
        Some(parent),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        kind,
        gtk::ButtonsType::Close,
        message,
    );
    dialog.set_title(title);
    dialog.run();
    dialog.close();
}

fn ask_text(parent: &gtk::Window, title: &str, prompt: &str, initial: &str) -> Option<String> {
    let dialog = Dialog::new();
    dialog.set_title(title);
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.add_button("Cancel", ResponseType::Cancel);
    dialog.add_button("OK", ResponseType::Accept);
    dialog.set_default_response(ResponseType::Accept);
    let area = dialog.content_area();
    area.set_spacing(8);
    area.set_border_width(16);
    let label = Label::new(Some(prompt));
    label.set_xalign(0.0);
    let entry = Entry::new();
    entry.set_text(initial);
    entry.set_activates_default(true);
    area.pack_start(&label, false, false, 0);
    area.pack_start(&entry, false, false, 0);
    area.show_all();
    let accepted = dialog.run() == ResponseType::Accept;
    let value = entry.text().to_string();
    dialog.close();
    if accepted {
        Some(value)
    } else {
        None
    }
}

fn ask_fields(
    parent: &gtk::Window,
    title: &str,
    fields: &[(&str, &str)],
) -> Option<Vec<String>> {
    let dialog = Dialog::new();
    dialog.set_title(title);
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.add_button("Cancel", ResponseType::Cancel);
    dialog.add_button("OK", ResponseType::Accept);
    dialog.set_default_response(ResponseType::Accept);
    let area = dialog.content_area();
    area.set_spacing(8);
    area.set_border_width(16);
    let mut entries = Vec::new();
    for (label_text, initial) in fields {
        let label = Label::new(Some(label_text));
        label.set_xalign(0.0);
        let entry = Entry::new();
        entry.set_text(initial);
        entry.set_activates_default(true);
        area.pack_start(&label, false, false, 0);
        area.pack_start(&entry, false, false, 0);
        entries.push(entry);
    }
    area.show_all();
    let accepted = dialog.run() == ResponseType::Accept;
    let values = entries.iter().map(|entry| entry.text().to_string()).collect();
    dialog.close();
    if accepted {
        Some(values)
    } else {
        None
    }
}

fn choose_open_files(
    parent: &gtk::Window,
    title: &str,
    filter_name: &str,
    extensions: &[&str],
    multiple: bool,
) -> Vec<PathBuf> {
    let dialog = FileChooserDialog::with_buttons(
        Some(title),
        Some(parent),
        FileChooserAction::Open,
        &[("Cancel", ResponseType::Cancel), ("Open", ResponseType::Accept)],
    );
    dialog.set_select_multiple(multiple);
    let filter = FileFilter::new();
    filter.set_name(Some(filter_name));
    for ext in extensions {
        filter.add_pattern(&format!("*.{ext}"));
        filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    dialog.add_filter(filter);
    let all = FileFilter::new();
    all.set_name(Some("All files"));
    all.add_pattern("*");
    dialog.add_filter(all);
    let accepted = dialog.run() == ResponseType::Accept;
    let paths = if accepted {
        dialog.filenames()
    } else {
        Vec::new()
    };
    dialog.close();
    paths
}

fn choose_save_file(
    parent: &gtk::Window,
    title: &str,
    suggested_name: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    let dialog = FileChooserDialog::with_buttons(
        Some(title),
        Some(parent),
        FileChooserAction::Save,
        &[("Cancel", ResponseType::Cancel), ("Save", ResponseType::Accept)],
    );
    dialog.set_do_overwrite_confirmation(true);
    dialog.set_current_name(suggested_name);
    let filter = FileFilter::new();
    filter.set_name(Some("Supported files"));
    for ext in extensions {
        filter.add_pattern(&format!("*.{ext}"));
        filter.add_pattern(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    dialog.add_filter(filter);
    let all = FileFilter::new();
    all.set_name(Some("All files"));
    all.add_pattern("*");
    dialog.add_filter(all);
    let accepted = dialog.run() == ResponseType::Accept;
    let path = if accepted {
        dialog.filename()
    } else {
        None
    };
    dialog.close();
    path
}

fn file_stem_suggestion(path: &Option<PathBuf>, suffix: &str, extension: &str) -> String {
    match path {
        Some(path) => {
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or("document");
            format!("{stem}{suffix}.{extension}")
        }
        None => format!("document{suffix}.{extension}"),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn image_scale_for(data: &ViewerData, w: f64, h: f64) -> f64 {
    let Some(ref pb) = *data.pixbuf.borrow() else {
        return 1.0;
    };
    let iw = f64::from(pb.width());
    let ih = f64::from(pb.height());
    if data.auto_fit.get()
        && (data.visual_zoom.get() - data.target_zoom.get()).abs() < 0.002
    {
        let fit = fit_scale(w, h, iw, ih, data.rotation.get());
        data.target_zoom.set(fit);
        data.visual_zoom.set(fit);
        fit
    } else {
        data.visual_zoom.get()
    }
}

fn image_content_rect(data: &ViewerData, w: f64, h: f64) -> (f64, f64, f64, f64) {
    let Some(ref pb) = *data.pixbuf.borrow() else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    let iw = f64::from(pb.width());
    let ih = f64::from(pb.height());
    let scale = image_scale_for(data, w, h);
    let quarter = data.rotation.get().rem_euclid(2) == 1;
    let draw_w = (if quarter { ih } else { iw }) * scale;
    let draw_h = (if quarter { iw } else { ih }) * scale;
    let cx = w * 0.5 + data.pan_x.get();
    let cy = h * 0.5 + data.pan_y.get();
    (cx - draw_w * 0.5, cy - draw_h * 0.5, draw_w, draw_h)
}

fn page_indices(data: &ViewerData) -> Vec<usize> {
    let pages = data.pages.borrow();
    if pages.is_empty() {
        return Vec::new();
    }
    let current = data.current_page.get().min(pages.len() - 1);
    if data.two_page.get() && pages.len() > 1 {
        let start = current - (current % 2);
        if start + 1 < pages.len() {
            vec![start, start + 1]
        } else {
            vec![start]
        }
    } else {
        vec![current]
    }
}

fn fit_scale_for_pages(data: &ViewerData, w: f64, h: f64) -> f64 {
    let pages = data.pages.borrow();
    let indices = page_indices(data);
    if indices.is_empty() {
        return 1.0;
    }
    let usable_w = (w - 40.0).max(80.0);
    let usable_h = (h - HUD_HEIGHT - 28.0).max(80.0);
    let gap = if indices.len() > 1 { 12.0 } else { 0.0 };
    let total_w: f64 = indices
        .iter()
        .filter_map(|&page| pages.get(page))
        .map(|page| page.width)
        .sum::<f64>()
        + gap;
    let max_h = indices
        .iter()
        .filter_map(|&page| pages.get(page))
        .map(|page| page.height)
        .fold(0.0_f64, f64::max);
    if total_w <= 0.0 || max_h <= 0.0 {
        return 1.0;
    }
    (usable_w / total_w).min(usable_h / max_h).max(0.05)
}

fn layout_engine_pages(data: &ViewerData, w: f64, h: f64) -> Vec<PageLayout> {
    let pages = data.pages.borrow();
    let indices = page_indices(data);
    if indices.is_empty() {
        return Vec::new();
    }
    let base_fit = fit_scale_for_pages(data, w, h);
    let zoom = data.doc_zoom.get().clamp(0.05, 60.0);
    let scale = (base_fit * zoom).clamp(0.05, 8.333);
    let gap_pt = if indices.len() > 1 { 12.0 } else { 0.0 };
    let total_w_pt: f64 = indices
        .iter()
        .filter_map(|&page| pages.get(page))
        .map(|page| page.width)
        .sum::<f64>()
        + gap_pt;
    let max_h_pt = indices
        .iter()
        .filter_map(|&page| pages.get(page))
        .map(|page| page.height)
        .fold(0.0_f64, f64::max);
    let total_w = total_w_pt * scale;
    let max_h = max_h_pt * scale;
    let usable_h = h - HUD_HEIGHT - 16.0;
    let x_start = (w - total_w) * 0.5;
    let y_top = 14.0 + (usable_h - max_h).max(0.0) * 0.5;
    let mut layouts = Vec::new();
    let mut cursor_x = x_start;
    for page in indices {
        let Some(size) = pages.get(page) else {
            continue;
        };
        let pw = size.width * scale;
        let ph = size.height * scale;
        let y = y_top + (max_h - ph) * 0.5;
        layouts.push(PageLayout {
            page,
            x: cursor_x,
            y,
            w: pw,
            h: ph,
            scale,
        });
        cursor_x += pw + gap_pt * scale;
    }
    layouts
}

impl AppState {
    fn set_fullscreen(&self, fullscreen: bool) {
        if fullscreen {
            self.window.fullscreen();
        } else {
            self.window.unfullscreen();
        }
        self.data.fullscreen.set(fullscreen);
    }

    fn toggle_fullscreen(&self) {
        self.set_fullscreen(!self.data.fullscreen.get());
    }

    fn show_notice(&self, title: &str, body: &str) {
        self.notice_title.set_text(title);
        self.notice_body.set_text(body);
        reveal(&self.notice_box);
    }

    fn hide_notice(&self) {
        self.notice_box.set_visible(false);
    }

    fn update_slideshow_label(&self) {
        self.slideshow_btn.set_label(if self.data.slideshow_active.get() {
            "Stop"
        } else {
            "Slideshow"
        });
    }

    fn toggle_slideshow(&self) {
        if self.data.slideshow_active.get() {
            self.stop_slideshow();
        } else {
            self.start_slideshow();
        }
    }

    fn start_slideshow(&self) {
        if !self.data.kind.get().is_image()
            || self.data.pixbuf.borrow().is_none()
            || self.data.gallery.borrow().len() <= 1
        {
            return;
        }
        self.data.info_was_visible.set(self.info_card.is_visible());
        self.data.slideshow_was_fullscreen.set(self.data.fullscreen.get());
        self.info_card.set_visible(false);
        self.hud.set_visible(false);
        self.sidebar_root.set_visible(false);
        self.tools_scroll.set_visible(false);
        self.set_fullscreen(true);
        self.data.slideshow_active.set(true);
        self.data.slideshow_paused.set(false);
        self.update_slideshow_label();
        let st = self.clone();
        let id = glib::timeout_add_seconds_local(4, move || {
            if st.data.slideshow_active.get() && !st.data.slideshow_paused.get() {
                st.step_gallery(1);
            }
            glib::ControlFlow::Continue
        });
        if let Some(previous) = self.data.slideshow_timer.borrow_mut().replace(id) {
            previous.remove();
        }
    }

    fn stop_slideshow(&self) {
        if !self.data.slideshow_active.get() {
            return;
        }
        self.data.slideshow_active.set(false);
        self.data.slideshow_paused.set(false);
        if let Some(id) = self.data.slideshow_timer.borrow_mut().take() {
            id.remove();
        }
        if !self.data.slideshow_was_fullscreen.get() {
            self.set_fullscreen(false);
        }
        self.hud.set_visible(true);
        self.update_slideshow_label();
        if self.data.info_was_visible.get() {
            self.info_card.set_visible(true);
            self.update_info_card();
        }
        self.sidebar_root.set_visible(self.data.sidebar_visible.get());
        self.tools_scroll.set_visible(self.data.tools_visible.get());
        self.update_nav_controls();
        self.canvas.queue_draw();
    }

    fn toggle_slideshow_pause(&self) {
        if self.data.slideshow_active.get() {
            self.data
                .slideshow_paused
                .set(!self.data.slideshow_paused.get());
        }
    }

    fn load_path(&self, path: PathBuf) {
        self.stop_slideshow();
        self.engine.borrow_mut().close_document();
        self.clear_document_views();
        let kind = DocumentKind::from_path(&path);
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("Untitled")
            .to_string();
        let ext = path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_uppercase)
            .unwrap_or_default();
        let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        self.data.kind.set(kind);
        *self.data.path.borrow_mut() = Some(path.clone());
        *self.data.format_name.borrow_mut() = ext;
        self.data.file_size.set(size);
        self.filename_lbl.set_text(&name);
        self.dims_lbl.set_text(kind.label());
        self.hide_notice();

        match kind {
            DocumentKind::Image => self.load_image(&path),
            DocumentKind::Pdf
            | DocumentKind::Word
            | DocumentKind::Sheet
            | DocumentKind::Slides => self.open_engine_document(&path, kind),
            DocumentKind::Text | DocumentKind::Markdown | DocumentKind::Html => {
                self.load_text_document(&path, kind)
            }
            DocumentKind::Csv => self.load_csv_document(&path),
            DocumentKind::Epub => self.load_epub_document(&path),
            DocumentKind::Video => {
                self.show_notice(
                    "Video",
                    "Video playback is not connected in the Rust viewer yet. The Qt viewer still plays local clips.",
                );
                self.update_nav_controls();
            }
            DocumentKind::Unsupported => {
                self.show_notice(
                    "Unsupported file",
                    "This file type is not supported by the Rust viewer yet.",
                );
                self.update_nav_controls();
            }
        }
        self.refresh_sidebar();
        self.refresh_tools_panel();
        self.update_info_card();
        self.update_nav_controls();
        self.canvas.queue_draw();
    }

    fn clear_document_views(&self) {
        *self.data.pixbuf.borrow_mut() = None;
        *self.data.rendered.borrow_mut() = None;
        *self.data.pages.borrow_mut() = Vec::new();
        *self.data.page_images.borrow_mut() = Vec::new();
        *self.data.chapters.borrow_mut() = Vec::new();
        *self.data.csv.borrow_mut() = None;
        *self.data.redact_marks.borrow_mut() = Vec::new();
        *self.data.annotations.borrow_mut() = Vec::new();
        *self.data.form_fields.borrow_mut() = Vec::new();
        self.data.page_texts.borrow_mut().clear();
        self.data.selected_boxes.borrow_mut().clear();
        self.data.search_hits.borrow_mut().clear();
        *self.data.search_highlight.borrow_mut() = None;
        self.data.search_index.set(-1);
        *self.data.search_query.borrow_mut() = String::new();
        self.data.current_page.set(0);
        self.data.two_page.set(false);
        self.data.doc_zoom.set(1.0);
        self.data.dirty.set(false);
        self.data.undo_available.set(false);
        self.data.redo_available.set(false);
        self.data.read_only.set(false);
        self.data.pdf_tool.set(PdfTool::Select);
        self.data.drag_start.set(None);
        self.data.drag_current.set(None);
        self.data.selection_anchor.set(None);
        self.data.selecting.set(false);
        self.data.crop_mode.set(false);
        self.data.paint_mode.set(false);
        *self.data.edit.borrow_mut() = ImageEdit::default();
        *self.data.paint_strokes.borrow_mut() = Vec::new();
        *self.data.paint_current.borrow_mut() = Vec::new();
        self.data.rotation.set(0);
        self.data.flip_h.set(false);
        self.data.flip_v.set(false);
        self.data.pan_x.set(0.0);
        self.data.pan_y.set(0.0);
        self.data.auto_fit.set(true);
        self.data.target_zoom.set(1.0);
        self.data.visual_zoom.set(1.0);
        self.text_view.buffer().expect("text view buffer").set_text("");
        self.text_scroll.set_visible(false);
        self.csv_scroll.set_visible(false);
        self.canvas.set_visible(true);
        self.search_bar.set_visible(false);
        self.data.search_open.set(false);
    }

    fn load_image(&self, path: &Path) {
        match media::load_image_file(path) {
            Ok(pixbuf) => {
                let ext = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .map(str::to_ascii_uppercase)
                    .unwrap_or_else(|| "IMAGE".into());
                *self.data.format_name.borrow_mut() = ext.clone();
                let dims = format!("{} × {} · {ext}", pixbuf.width(), pixbuf.height());
                self.dims_lbl.set_text(&dims);
                *self.data.pixbuf.borrow_mut() = Some(pixbuf.clone());
                *self.data.rendered.borrow_mut() = Some(pixbuf);
                let (gallery, index) = collect_neighbors(path);
                *self.data.gallery.borrow_mut() = gallery;
                self.data.gallery_index.set(index.unwrap_or(0));
                self.data.auto_fit.set(true);
                self.data.target_zoom.set(1.0);
                self.data.visual_zoom.set(1.0);
                self.data.pan_x.set(0.0);
                self.data.pan_y.set(0.0);
                self.data.rotation.set(0);
                self.data.flip_h.set(false);
                self.data.flip_v.set(false);
                self.hide_notice();
                self.canvas.set_visible(true);
                self.canvas.queue_draw();
            }
            Err(error) => {
                self.show_notice(
                    "Cannot display this image",
                    &format!("{error}\n\nSupported image formats: PNG, JPEG, WebP, GIF, BMP, TIFF, SVG, SVGZ."),
                );
            }
        }
    }

    fn open_engine_document(&self, path: &Path, kind: DocumentKind) {
        let Some(engine_kind) = kind.engine_kind() else {
            return;
        };
        let path_text = path.to_string_lossy().to_string();
        let mut password: Option<String> = None;
        let opened = loop {
            let result = self
                .engine
                .borrow_mut()
                .open(&path_text, engine_kind, password.as_deref());
            if result.ok {
                break result;
            }
            if result.code == "password_required" && password.is_none() {
                if let Some(value) = ask_text(
                    &self.window,
                    "Password required",
                    "This PDF is password protected. Enter the password:",
                    "",
                ) {
                    password = Some(value);
                    continue;
                }
            }
            self.show_notice("Cannot open this document", &result.error);
            self.dims_lbl
                .set_text(&format!("{} · not opened", kind.label()));
            return;
        };
        *self.data.pages.borrow_mut() = opened.pages.clone();
        self.data.current_page.set(0);
        self.data.two_page.set(false);
        self.data.doc_zoom.set(1.0);
        let editable = opened.doc["editable"].as_bool().unwrap_or(kind == DocumentKind::Pdf);
        let read_only = kind != DocumentKind::Pdf || !editable;
        self.data.read_only.set(read_only);
        let _ = self.engine.borrow_mut().info();
        if self.data.read_only.get() {
            *self.data.annotations.borrow_mut() = Vec::new();
            *self.data.form_fields.borrow_mut() = Vec::new();
        } else {
            if let Ok(result) = self.engine.borrow_mut().tool("annot.list", json!({})) {
                *self.data.annotations.borrow_mut() = result["comments"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
            if let Ok(result) = self.engine.borrow_mut().tool("form.fields", json!({})) {
                *self.data.form_fields.borrow_mut() = result["fields"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
        }
        self.hide_notice();
        self.canvas.set_visible(true);
        self.render_engine_pages();
    }

    fn load_text_document(&self, path: &Path, kind: DocumentKind) {
        match content::read_text_file(path) {
            Ok(source) => {
                let text = match kind {
                    DocumentKind::Markdown => content::markdown_to_text(&source),
                    DocumentKind::Html => content::html_to_text(&source),
                    _ => source,
                };
                let buffer = self.text_view.buffer().expect("text view buffer");
                buffer.set_text(&text);
                self.text_scroll.set_no_show_all(false);
                reveal(&self.text_scroll);
                self.canvas.set_visible(false);
                self.dims_lbl.set_text(kind.label());
                self.hide_notice();
            }
            Err(error) => {
                self.show_notice("Cannot read this file", &error);
                self.dims_lbl.set_text(kind.label());
            }
        }
    }

    fn load_csv_document(&self, path: &Path) {
        match content::load_csv(path) {
            Ok(table) => {
                self.populate_csv_view(&table);
                let dims = format!(
                    "{} rows · {} columns{}",
                    table.rows.len(),
                    table.headers.len(),
                    if table.truncated { " · truncated" } else { "" }
                );
                self.dims_lbl.set_text(&dims);
                *self.data.csv.borrow_mut() = Some(table);
                reveal(&self.csv_scroll);
                self.canvas.set_visible(false);
                self.hide_notice();
            }
            Err(error) => {
                self.show_notice("Cannot read this table", &error);
            }
        }
    }

    fn populate_csv_view(&self, table: &CsvTable) {
        let types: Vec<glib::Type> = table
            .headers
            .iter()
            .map(|_| glib::Type::STRING)
            .collect();
        let store = ListStore::new(&types);
        for row in &table.rows {
            let pairs: Vec<(u32, &dyn ToValue)> = row
                .iter()
                .enumerate()
                .map(|(index, value)| (index as u32, value as &dyn ToValue))
                .collect();
            store.insert_with_values(None, &pairs);
        }
        self.csv_tree.set_model(Some(&store));
        while let Some(column) = self.csv_tree.columns().first() {
            self.csv_tree.remove_column(column);
        }
        for (index, header) in table.headers.iter().enumerate() {
            let renderer = CellRendererText::new();
            let column = TreeViewColumn::new();
            column.set_title(header);
            CellLayoutExt::pack_start(&column, &renderer, true);
            CellLayoutExt::add_attribute(&column, &renderer, "text", index as i32);
            column.set_resizable(true);
            self.csv_tree.append_column(&column);
        }
    }

    fn load_epub_document(&self, path: &Path) {
        match content::load_epub(path) {
            Ok(chapters) => {
                *self.data.chapters.borrow_mut() = chapters;
                self.data.chapter_index.set(0);
                self.text_scroll.set_no_show_all(false);
                reveal(&self.text_scroll);
                self.canvas.set_visible(false);
                self.update_chapter_view();
                self.hide_notice();
            }
            Err(error) => {
                self.show_notice("Cannot read this EPUB", &error);
                self.dims_lbl.set_text("EPUB");
            }
        }
    }

    fn update_chapter_view(&self) {
        let chapters = self.data.chapters.borrow();
        if chapters.is_empty() {
            return;
        }
        let index = self
            .data
            .chapter_index
            .get()
            .min(chapters.len().saturating_sub(1));
        let chapter = &chapters[index];
        let body = chapter.text.trim();
        let title = chapter.title.trim();
        let text = if body.to_lowercase().starts_with(&title.to_lowercase()) {
            body.to_string()
        } else {
            format!("{title}\n\n{body}")
        };
        let buffer = self.text_view.buffer().expect("text view buffer");
        buffer.set_text(&text);
        self.dims_lbl.set_text(&format!(
            "EPUB · Chapter {} of {}",
            index + 1,
            chapters.len()
        ));
    }

    fn settings_action_enabled(&self) -> bool {
        self.data.kind.get().is_pdf() && !self.data.read_only.get()
    }

    fn render_engine_pages(&self) {
        if !self.data.kind.get().is_paged() {
            return;
        }
        if self.data.render_busy.get() {
            return;
        }
        let w = f64::from(self.canvas.allocated_width());
        let h = f64::from(self.canvas.allocated_height());
        if w < 20.0 || h < 20.0 {
            return;
        }
        self.data.render_busy.set(true);
        let scale = (fit_scale_for_pages(&self.data, w, h) * self.data.doc_zoom.get())
            .clamp(0.05, 8.333);
        let indices = page_indices(&self.data);
        let mut images: Vec<(usize, gtk::gdk_pixbuf::Pixbuf)> = Vec::new();
        let mut first_error: Option<String> = None;
        {
            let mut engine = self.engine.borrow_mut();
            for page in indices {
                match engine.render(page, scale) {
                    Ok(result) => match media::load_image_file(&result.path) {
                        Ok(pixbuf) => images.push((page, pixbuf)),
                        Err(error) => {
                            if first_error.is_none() {
                                first_error = Some(error);
                            }
                        }
                    },
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            }
        }
        self.data.render_busy.set(false);
        if let Some(error) = first_error {
            if images.is_empty() {
                self.show_notice("Cannot render this page", &error);
                return;
            }
        }
        *self.data.page_images.borrow_mut() = images;
        self.data.doc_render_scale.set(scale);
        *self.data.page_layouts.borrow_mut() =
            layout_engine_pages(&self.data, w, h);
        self.update_nav_controls();
        self.canvas.queue_draw();
    }

    fn schedule_layout_refresh(&self) {
        if self.data.render_deferred.get() {
            return;
        }
        self.data.render_deferred.set(true);
        let st = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
            st.data.render_deferred.set(false);
            if st.data.kind.get().is_paged() {
                st.render_engine_pages();
            } else if st.data.kind.get().is_image() {
                st.update_nav_controls();
                st.canvas.queue_draw();
            }
        });
    }

    fn ensure_page_text(&self, page: usize) -> Option<TextResult> {
        if let Some(cached) = self.data.page_texts.borrow().get(&page).cloned() {
            return Some(cached);
        }
        let result = self.engine.borrow_mut().text(page).ok()?;
        self.data.page_texts.borrow_mut().insert(page, result.clone());
        Some(result)
    }

    fn go_to_page(&self, page: usize) {
        let count = self.data.pages.borrow().len();
        if count == 0 {
            return;
        }
        let target = page.min(count - 1);
        if self.data.two_page.get() {
            let start = target - (target % 2);
            if self.data.current_page.get() == start {
                return;
            }
            self.data.current_page.set(start);
        } else {
            if self.data.current_page.get() == target {
                return;
            }
            self.data.current_page.set(target);
        }
        self.data.selected_boxes.borrow_mut().clear();
        *self.data.search_highlight.borrow_mut() = None;
        self.render_engine_pages();
    }

    fn step_page(&self, delta: isize) {
        let count = self.data.pages.borrow().len();
        if count == 0 {
            return;
        }
        let step = if self.data.two_page.get() { 2 } else { 1 };
        let current = self.data.current_page.get() as isize;
        let next = (current + delta * step).clamp(0, count.saturating_sub(1) as isize);
        self.go_to_page(next as usize);
    }

    fn step_gallery(&self, delta: isize) {
        if self.data.kind.get().is_image() {
            let gallery = self.data.gallery.borrow();
            if gallery.is_empty() {
                return;
            }
            let current = self.data.gallery_index.get();
            if let Some(index) = step_index(current, gallery.len(), delta) {
                let path = gallery[index].clone();
                drop(gallery);
                self.load_path(path);
                self.refresh_sidebar();
            }
        } else if self.data.kind.get() == DocumentKind::Epub {
            let count = self.data.chapters.borrow().len();
            if count == 0 {
                return;
            }
            let current = self.data.chapter_index.get();
            if let Some(index) = step_index(current, count, delta) {
                self.data.chapter_index.set(index);
                self.update_chapter_view();
                self.refresh_sidebar();
                self.update_nav_controls();
            }
        } else if self.data.kind.get().is_paged() {
            self.step_page(delta);
        }
    }

    fn zoom_in(&self) {
        if self.data.kind.get().is_image() {
            self.set_image_zoom(self.data.target_zoom.get() * 1.25);
        } else if self.data.kind.get().is_paged() {
            self.data
                .doc_zoom
                .set((self.data.doc_zoom.get() * 1.25).min(60.0));
            self.render_engine_pages();
        }
    }

    fn zoom_out(&self) {
        if self.data.kind.get().is_image() {
            self.set_image_zoom(self.data.target_zoom.get() / 1.25);
        } else if self.data.kind.get().is_paged() {
            self.data
                .doc_zoom
                .set((self.data.doc_zoom.get() / 1.25).max(0.05));
            self.render_engine_pages();
        }
    }

    fn set_image_zoom(&self, zoom: f64) {
        let value = clamp_zoom(zoom);
        self.data.auto_fit.set(false);
        self.data.target_zoom.set(value);
        self.zoom_spring.set_target(value);
        self.clamp_image_pan(value);
        self.update_nav_controls();
        self.update_info_card();
    }

    fn clamp_image_pan(&self, scale: f64) {
        let Some(ref pb) = *self.data.pixbuf.borrow() else {
            return;
        };
        let w = f64::from(self.canvas.allocated_width());
        let h = f64::from(self.canvas.allocated_height());
        let (px, py) = clamp_pan(
            self.data.pan_x.get(),
            self.data.pan_y.get(),
            w,
            h,
            f64::from(pb.width()),
            f64::from(pb.height()),
            scale,
            self.data.rotation.get(),
        );
        self.data.pan_x.set(px);
        self.data.pan_y.set(py);
    }

    fn fit_current(&self) {
        if self.data.kind.get().is_image() {
            if self.data.pixbuf.borrow().is_none() {
                return;
            }
            self.data.auto_fit.set(true);
            self.data.pan_x.set(0.0);
            self.data.pan_y.set(0.0);
            let w = f64::from(self.canvas.allocated_width());
            let h = f64::from(self.canvas.allocated_height());
            let fit = match *self.data.pixbuf.borrow() {
                Some(ref pb) => fit_scale(
                    w,
                    h,
                    f64::from(pb.width()),
                    f64::from(pb.height()),
                    self.data.rotation.get(),
                ),
                None => 1.0,
            };
            self.data.target_zoom.set(fit);
            self.zoom_spring.set_target(fit);
            self.update_nav_controls();
            self.update_info_card();
            self.canvas.queue_draw();
        } else if self.data.kind.get().is_paged() {
            self.data.doc_zoom.set(1.0);
            self.data.pan_x.set(0.0);
            self.data.pan_y.set(0.0);
            self.render_engine_pages();
        }
    }

    fn actual_size(&self) {
        if self.data.kind.get().is_image() {
            let w = f64::from(self.canvas.allocated_width());
            let h = f64::from(self.canvas.allocated_height());
            if let Some(ref pb) = *self.data.pixbuf.borrow() {
                let fit = fit_scale(
                    w,
                    h,
                    f64::from(pb.width()),
                    f64::from(pb.height()),
                    self.data.rotation.get(),
                );
                if fit > 0.0 {
                    self.set_image_zoom(1.0 / fit);
                    self.data.pan_x.set(0.0);
                    self.data.pan_y.set(0.0);
                }
            }
        } else if self.data.kind.get().is_paged() {
            let w = f64::from(self.canvas.allocated_width());
            let h = f64::from(self.canvas.allocated_height());
            let fit = fit_scale_for_pages(&self.data, w, h);
            if fit > 0.0 {
                self.data.doc_zoom.set(1.0 / fit);
                self.render_engine_pages();
            }
        }
    }

    fn rotate(&self, delta: i32) {
        if self.data.kind.get().is_image() {
            if self.data.pixbuf.borrow().is_none() {
                return;
            }
            let next = (self.data.rotation.get() + delta).rem_euclid(4);
            self.data.rotation.set(next);
            if self.data.auto_fit.get() {
                self.fit_current();
            } else {
                self.clamp_image_pan(self.data.target_zoom.get());
                self.update_info_card();
            }
            self.canvas.queue_draw();
        } else if self.settings_action_enabled() {
            let page = self.data.current_page.get();
            let degrees = if delta < 0 { 270 } else { 90 };
            if let Err(error) = self.engine.borrow_mut().tool(
                "page.rotate",
                json!({"pages": [page + 1], "degrees": degrees}),
            ) {
                show_message(&self.window, "Page rotation failed", &error, MessageType::Error);
                return;
            }
            self.after_engine_mutation();
        }
    }

    fn toggle_flip(&self, horizontal: bool) {
        if !self.data.kind.get().is_image() || self.data.pixbuf.borrow().is_none() {
            return;
        }
        if horizontal {
            self.data.flip_h.set(!self.data.flip_h.get());
        } else {
            self.data.flip_v.set(!self.data.flip_v.get());
        }
        self.update_info_card();
        self.canvas.queue_draw();
    }

    fn reset_view(&self) {
        if self.data.kind.get().is_image() {
            if self.data.pixbuf.borrow().is_none() {
                return;
            }
            self.data.rotation.set(0);
            self.data.flip_h.set(false);
            self.data.flip_v.set(false);
            self.data.pan_x.set(0.0);
            self.data.pan_y.set(0.0);
            self.data.auto_fit.set(true);
            self.fit_current();
        } else if self.data.kind.get().is_paged() {
            self.data.doc_zoom.set(1.0);
            self.data.pan_x.set(0.0);
            self.data.pan_y.set(0.0);
            self.render_engine_pages();
        }
    }

    fn copy_image(&self) {
        let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
        if let Some(ref pb) = *self.data.rendered.borrow() {
            clipboard.set_image(pb);
        }
    }

    fn copy_selection(&self) {
        if self.data.kind.get().is_paged() {
            let boxes = self.data.selected_boxes.borrow();
            if !boxes.is_empty() {
                let text = boxes
                    .iter()
                    .map(|item| item.text.trim())
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !text.is_empty() {
                    gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(&text);
                }
            }
        }
    }

    fn apply_image_edits(&self) {
        let Some(ref source) = *self.data.pixbuf.borrow() else {
            return;
        };
        let edit = self.data.edit.borrow().clone();
        let strokes = self.data.paint_strokes.borrow().clone();
        if edit.is_identity() && strokes.is_empty() {
            *self.data.rendered.borrow_mut() = Some(source.clone());
        } else if let Some(mut rgba) = image_edit::pixbuf_to_rgba(source) {
            let mut filtered = image_edit::apply_filters(&rgba, &edit);
            if !strokes.is_empty() {
                burn_strokes(&mut filtered, &strokes);
            }
            rgba = filtered;
            if let Some(pixbuf) = image_edit::rgba_to_pixbuf(&rgba) {
                *self.data.rendered.borrow_mut() = Some(pixbuf);
            }
        }
        self.update_info_card();
        self.canvas.queue_draw();
    }

    fn reset_image_edits(&self) {
        *self.data.edit.borrow_mut() = ImageEdit::default();
        self.data.paint_strokes.borrow_mut().clear();
        self.data.paint_current.borrow_mut().clear();
        self.data.crop_mode.set(false);
        self.data.paint_mode.set(false);
        self.apply_image_edits();
        self.refresh_tools_panel();
    }

    fn save_image_copy(&self) {
        let Some(ref rendered) = *self.data.rendered.borrow() else {
            show_message(&self.window, "Nothing to save", "Open an image first.", MessageType::Info);
            return;
        };
        let suggestion = file_stem_suggestion(&self.data.path.borrow(), "-copy", "png");
        let Some(target) = choose_save_file(
            &self.window,
            "Save image copy",
            &suggestion,
            &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
        ) else {
            return;
        };
        let Some(mut rgba) = image_edit::pixbuf_to_rgba(rendered) else {
            show_message(&self.window, "Save failed", "The image could not be read.", MessageType::Error);
            return;
        };
        if self.data.crop_mode.get() {
            rgba = image_edit::crop_normalized(&rgba, self.data.crop_rect.get());
        }
        let transformed = image_edit::transform_view(
            &rgba,
            self.data.rotation.get(),
            self.data.flip_h.get(),
            self.data.flip_v.get(),
        );
        match save_image_copy(&transformed, &target) {
            Ok(()) => {
                self.data.crop_mode.set(false);
                self.refresh_tools_panel();
                self.canvas.queue_draw();
                show_message(
                    &self.window,
                    "Image saved",
                    &format!("Saved a new copy to {}", target.display()),
                    MessageType::Info,
                );
            }
            Err(error) => show_message(&self.window, "Save failed", &error, MessageType::Error),
        }
    }

    fn set_image_edit(&self, key: &str, value: i32) {
        {
            let mut edit = self.data.edit.borrow_mut();
            match key {
                "brightness" => edit.brightness = value,
                "contrast" => edit.contrast = value,
                "saturation" => edit.saturation = value,
                "sharpness" => edit.sharpness = value,
                "shadows" => edit.shadows = value,
                _ => {}
            }
        }
        self.apply_image_edits();
    }

    fn update_info_card(&self) {
        let kind = self.data.kind.get();
        let path = self.data.path.borrow().clone();
        let path_text = path
            .as_ref()
            .map(|value| value.display().to_string())
            .unwrap_or_default();
        let text = match kind {
            DocumentKind::Image => {
                let zoom = if self.data.kind.get().is_image() {
                    let w = f64::from(self.canvas.allocated_width().max(1));
                    let h = f64::from(self.canvas.allocated_height().max(1));
                    let scale = image_scale_for(&self.data, w, h);
                    (scale * 100.0).round() as i32
                } else {
                    100
                };
                let dims = self
                    .data
                    .pixbuf
                    .borrow()
                    .as_ref()
                    .map(|pb| format!("{} × {} px", pb.width(), pb.height()))
                    .unwrap_or_else(|| "No image".into());
                if self.data.path.borrow().is_none() {
                    "No image loaded.".into()
                } else {
                    let flips = match (self.data.flip_h.get(), self.data.flip_v.get()) {
                        (true, true) => "Horizontal + vertical",
                        (true, false) => "Horizontal",
                        (false, true) => "Vertical",
                        (false, false) => "None",
                    };
                    format!(
                        "File: {}\nFormat: {}\nDimensions: {}\nSize: {}\nZoom: {zoom}%  ·  Rotation: {}°\nFlip: {flips}\nPath: {}",
                        path.as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        self.data.format_name.borrow(),
                        dims,
                        format_bytes(self.data.file_size.get()),
                        self.data.rotation.get().rem_euclid(4) * 90,
                        path_text
                    )
                }
            }
            kind if kind.is_paged() => {
                let page_count = self.data.pages.borrow().len();
                let engine = self.engine.borrow();
                let doc = &engine.doc;
                let title = doc["title"].as_str().unwrap_or("");
                let author = doc["author"].as_str().unwrap_or("");
                let subject = doc["subject"].as_str().unwrap_or("");
                let mut lines = vec![
                    format!("File: {}", self.filename_lbl.text()),
                    format!("Kind: {}", kind.label()),
                    format!("Pages: {page_count}"),
                    format!("Size: {}", format_bytes(self.data.file_size.get())),
                ];
                if !title.is_empty() {
                    lines.push(format!("Title: {title}"));
                }
                if !author.is_empty() {
                    lines.push(format!("Author: {author}"));
                }
                if !subject.is_empty() {
                    lines.push(format!("Subject: {subject}"));
                }
                lines.push(format!(
                    "Edit state: {}",
                    if self.data.read_only.get() {
                        "read-only"
                    } else if self.data.dirty.get() {
                        "working copy has changes"
                    } else {
                        "unchanged"
                    }
                ));
                for warning in &engine.warnings {
                    lines.push(format!("Note: {warning}"));
                }
                lines.push(format!("Path: {path_text}"));
                lines.join("\n")
            }
            DocumentKind::Epub => {
                let chapters = self.data.chapters.borrow();
                format!(
                    "File: {}\nKind: EPUB\nChapter: {} of {}\nSize: {}\nPath: {}",
                    self.filename_lbl.text(),
                    self.data.chapter_index.get() + 1,
                    chapters.len().max(1),
                    format_bytes(self.data.file_size.get()),
                    path_text
                )
            }
            DocumentKind::Csv => {
                let csv = self.data.csv.borrow();
                let (rows, cols) = csv
                    .as_ref()
                    .map(|table| (table.rows.len(), table.headers.len()))
                    .unwrap_or((0, 0));
                format!(
                    "File: {}\nKind: CSV / TSV\nRows: {rows}\nColumns: {cols}\nSize: {}\nPath: {}",
                    self.filename_lbl.text(),
                    format_bytes(self.data.file_size.get()),
                    path_text
                )
            }
            _ => format!(
                "File: {}\nKind: {}\nSize: {}\nPath: {}",
                self.filename_lbl.text(),
                kind.label(),
                format_bytes(self.data.file_size.get()),
                path_text
            ),
        };
        self.info_text.set_text(&text);
        let image = kind.is_image();
        self.info_actions.set_visible(image);
        self.info_actions2.set_visible(image);
        if image {
            self.info_actions.show_all();
            self.info_actions2.show_all();
        }
    }

    fn update_nav_controls(&self) {
        let kind = self.data.kind.get();
        let has_image = kind.is_image() && self.data.pixbuf.borrow().is_some();
        let paged = kind.is_paged();
        let page_count = self.data.pages.borrow().len();
        let chapters = self.data.chapters.borrow().len();
        self.slideshow_btn
            .set_visible(kind.is_image() && self.data.gallery.borrow().len() > 1);
        self.edit_btn.set_visible(kind.is_image());
        self.tools_btn
            .set_visible(kind.is_pdf() && !self.data.read_only.get());
        self.find_btn
            .set_visible(paged || kind == DocumentKind::Epub || kind.is_text_like());
        self.save_btn
            .set_visible(kind.is_image() || (kind.is_pdf() && !self.data.read_only.get()));
        self.save_btn
            .set_sensitive(kind.is_image() && has_image || kind.is_pdf() && !self.data.read_only.get());
        self.print_btn.set_visible(has_image || paged);
        self.print_btn.set_sensitive(has_image || paged);
        self.zoom_out_btn.set_visible(has_image || paged);
        self.zoom_lbl.set_visible(has_image || paged);
        self.zoom_in_btn.set_visible(has_image || paged);
        self.fit_btn.set_visible(has_image || paged);
        self.rot_l_btn.set_visible(has_image);
        self.rot_r_btn.set_visible(has_image);
        self.page_entry.set_visible(paged && page_count > 0);
        self.page_total.set_visible(paged && page_count > 0);
        self.two_page_btn.set_visible(paged && page_count > 1);
        self.prev_btn.set_visible(has_image || paged || chapters > 0);
        self.next_btn.set_visible(has_image || paged || chapters > 0);
        self.info_btn.set_visible(true);
        self.prev_btn
            .set_sensitive(has_image && self.data.gallery.borrow().len() > 1
                || paged && self.data.current_page.get() > 0
                || kind == DocumentKind::Epub && self.data.chapter_index.get() > 0);
        self.next_btn
            .set_sensitive(has_image && self.data.gallery.borrow().len() > 1
                || paged && self.data.current_page.get() + 1 < page_count
                || kind == DocumentKind::Epub
                    && self.data.chapter_index.get() + 1 < chapters);
        let label = if has_image {
            let w = f64::from(self.canvas.allocated_width().max(1));
            let h = f64::from(self.canvas.allocated_height().max(1));
            format!("{}%", (image_scale_for(&self.data, w, h) * 100.0).round() as i32)
        } else if paged {
            format!("{}%", (self.data.doc_render_scale.get() * 100.0).round() as i32)
        } else {
            String::new()
        };
        self.zoom_lbl.set_label(&label);
        if paged && page_count > 0 {
            if !self.page_entry.has_focus() {
                self.page_entry
                    .set_text(&(self.data.current_page.get() + 1).to_string());
            }
            self.page_total.set_text(&format!("/ {page_count}"));
        } else {
            self.page_total.set_text("");
        }
        let mut subtitle = if has_image {
            let dims = self
                .data
                .pixbuf
                .borrow()
                .as_ref()
                .map(|pb| format!("{} × {} · {}", pb.width(), pb.height(), self.data.format_name.borrow()))
                .unwrap_or_default();
            dims
        } else if paged && page_count > 0 {
            let page = self.data.current_page.get().min(page_count - 1) + 1;
            let tool = if self.data.pdf_tool.get() != PdfTool::Select {
                format!(" · {}", self.data.pdf_tool.get().label())
            } else {
                String::new()
            };
            format!("{} · Page {page} of {page_count}{tool}", kind.label())
        } else if kind == DocumentKind::Epub && chapters > 0 {
            format!(
                "EPUB · Chapter {} of {chapters}",
                self.data.chapter_index.get().min(chapters - 1) + 1
            )
        } else {
            kind.label().to_string()
        };
        if self.data.flip_h.get() || self.data.flip_v.get() {
            subtitle.push_str(" · Flipped");
        }
        if paged && self.data.dirty.get() {
            subtitle.push_str(" · Edited");
        }
        self.dims_lbl.set_text(&subtitle);
        let dirty_prefix = if kind.is_pdf() && self.data.dirty.get() {
            "• "
        } else {
            ""
        };
        let title = self
            .data
            .path
            .borrow()
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Viewer")
            .to_string();
        self.filename_lbl.set_text(&format!("{dirty_prefix}{title}"));
    }

    fn refresh_sidebar(&self) {
        if !self.data.sidebar_visible.get() {
            self.sidebar_list.show_all();
            return;
        }
        for child in self.sidebar_list.children() {
            self.sidebar_list.remove(&child);
        }
        let kind = self.data.kind.get();
        let st = self.clone();
        match kind {
            DocumentKind::Image => {
                let gallery = self.data.gallery.borrow().clone();
                let current = self.data.gallery_index.get();
                for (index, path) in gallery.iter().take(160).enumerate() {
                    let button = Button::new();
                    button.set_relief(gtk::ReliefStyle::None);
                    button.set_tooltip_text(path.file_name().and_then(|n| n.to_str()));
                    button.style_context().add_class("viewer-thumb");
                    if index == current {
                        button.style_context().add_class("active");
                    }
                    let column = Box::new(Orientation::Vertical, 4);
                    let image = match media::load_image_file_at_scale(path, 92, 64, true) {
                        Ok(pixbuf) => gtk::Image::from_pixbuf(Some(&pixbuf)),
                        Err(_) => gtk::Image::from_icon_name(Some("image-missing"), gtk::IconSize::LargeToolbar),
                    };
                    image.set_pixel_size(64);
                    let label = Label::new(Some(
                        path.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                    ));
                    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                    label.set_max_width_chars(22);
                    label.style_context().add_class("viewer-thumb-label");
                    column.pack_start(&image, false, false, 0);
                    column.pack_start(&label, false, false, 0);
                    button.add(&column);
                    let st_load = st.clone();
                    let target = path.clone();
                    button.connect_clicked(move |_| {
                        st_load.load_path(target.clone());
                    });
                    self.sidebar_list.pack_start(&button, false, false, 0);
                }
            }
            kind if kind.is_paged() => {
                let page_count = self.data.pages.borrow().len();
                let current = self.data.current_page.get();
                let show_thumbs = page_count <= 60;
                for page in 0..page_count.min(200) {
                    let button = Button::new();
                    button.set_relief(gtk::ReliefStyle::None);
                    button.style_context().add_class("viewer-thumb");
                    if page == current || self.data.two_page.get() && (current % 2 == 0 || current % 2 == 1) && (page == current || page + 1 == current) {
                        button.style_context().add_class("active");
                    }
                    let column = Box::new(Orientation::Vertical, 4);
                    if show_thumbs {
                        let thumb = {
                            let mut engine = self.engine.borrow_mut();
                            engine
                                .render(page, 0.16)
                                .ok()
                                .and_then(|result| media::load_image_file(&result.path).ok())
                        };
                        let image = match thumb {
                            Some(pixbuf) => gtk::Image::from_pixbuf(Some(&pixbuf)),
                            None => gtk::Image::from_icon_name(Some("x-office-document"), gtk::IconSize::LargeToolbar),
                        };
                        column.pack_start(&image, false, false, 0);
                    }
                    let label = Label::new(Some(&format!("Page {}", page + 1)));
                    label.style_context().add_class("viewer-thumb-label");
                    column.pack_start(&label, false, false, 0);
                    button.add(&column);
                    let st_page = st.clone();
                    button.connect_clicked(move |_| st_page.go_to_page(page));
                    self.sidebar_list.pack_start(&button, false, false, 0);
                }
            }
            DocumentKind::Epub => {
                let chapters = self.data.chapters.borrow().clone();
                let current = self.data.chapter_index.get();
                for (index, chapter) in chapters.iter().enumerate() {
                    let button = Button::with_label(&chapter.title);
                    button.set_relief(gtk::ReliefStyle::None);
                    button.style_context().add_class("viewer-thumb");
                    if index == current {
                        button.style_context().add_class("active");
                    }
                    let st_chapter = st.clone();
                    button.connect_clicked(move |_| {
                        st_chapter.data.chapter_index.set(index);
                        st_chapter.update_chapter_view();
                        st_chapter.refresh_sidebar();
                        st_chapter.update_nav_controls();
                    });
                    self.sidebar_list.pack_start(&button, false, false, 0);
                }
            }
            _ => {
                let label = Label::new(Some("No page rail for this document."));
                label.style_context().add_class("viewer-thumb-label");
                self.sidebar_list.pack_start(&label, false, false, 8);
            }
        }
        self.sidebar_list.show_all();
    }

    fn toggle_sidebar(&self) {
        let visible = !self.data.sidebar_visible.get();
        self.data.sidebar_visible.set(visible);
        self.sidebar_root.set_visible(visible);
        if visible {
            reveal(&self.sidebar_root);
            self.refresh_sidebar();
        }
        self.sidebar_btn.set_label(if visible { "Hide rail" } else { "Sidebar" });
        self.canvas.queue_draw();
        if self.data.kind.get().is_paged() {
            self.render_engine_pages();
        }
    }

    fn toggle_tools(&self) {
        let visible = !self.data.tools_visible.get();
        self.data.tools_visible.set(visible);
        self.tools_scroll.set_visible(visible);
        if visible {
            reveal(&self.tools_scroll);
            self.refresh_tools_panel();
        }
        self.tools_btn.set_label(if visible { "Hide tools" } else { "Tools" });
        if self.data.kind.get().is_paged() {
            self.schedule_layout_refresh();
        }
    }

    fn after_engine_mutation(&self) {
        let refresh = {
            let mut engine = self.engine.borrow_mut();
            engine.info().ok()
        };
        let _ = refresh;
        self.data.dirty.set(true);
        self.data
            .undo_available
            .set(!self.data.read_only.get());
        self.data
            .redo_available
            .set(!self.data.read_only.get());
        self.data.page_texts.borrow_mut().clear();
        self.data.selected_boxes.borrow_mut().clear();
        if !self.data.read_only.get() {
            let mut engine = self.engine.borrow_mut();
            if let Ok(result) = engine.tool("annot.list", json!({})) {
                *self.data.annotations.borrow_mut() = result["comments"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
            if let Ok(result) = engine.tool("form.fields", json!({})) {
                *self.data.form_fields.borrow_mut() = result["fields"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
        }
        let page_count = self.data.pages.borrow().len();
        if self.data.current_page.get() >= page_count.max(1) {
            self.data.current_page.set(page_count.saturating_sub(1));
        }
        self.refresh_sidebar();
        self.refresh_tools_panel();
        self.update_info_card();
        self.render_engine_pages();
    }
}

fn parse_page_list(input: &str, count: usize) -> Option<Vec<usize>> {
    let mut pages = Vec::new();
    for part in input.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start, end)) = part.split_once('-') {
            let start: usize = start.trim().parse().ok()?;
            let end: usize = end.trim().parse().ok()?;
            if start == 0 || end < start || end > count {
                return None;
            }
            for page in start..=end {
                pages.push(page - 1);
            }
        } else {
            let page: usize = part.parse().ok()?;
            if page == 0 || page > count {
                return None;
            }
            pages.push(page - 1);
        }
    }
    pages.sort_unstable();
    pages.dedup();
    if pages.is_empty() {
        None
    } else {
        Some(pages)
    }
}

fn tool_button(label: &str, tip: &str) -> Button {
    let button = Button::with_label(label);
    button.set_focus_on_click(false);
    button.set_tooltip_text(Some(tip));
    button.style_context().add_class("viewer-btn");
    button
}

fn section_label(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.set_xalign(0.0);
    label.style_context().add_class("viewer-section-title");
    label
}

impl AppState {
    fn refresh_tools_panel(&self) {
        for child in self.tools_box.children() {
            self.tools_box.remove(&child);
        }
        let kind = self.data.kind.get();
        if kind.is_image() {
            self.build_image_tools();
        } else if kind.is_pdf() && !self.data.read_only.get() {
            self.build_pdf_tools();
        } else if kind.is_paged() {
            let label = Label::new(Some(if self.data.read_only.get() {
                "This document is read-only. The document engine displays it with our Rust Office/CraftLibs crates; editing tools are available for PDF only."
            } else {
                "No tools for this document."
            }));
            label.set_line_wrap(true);
            label.set_xalign(0.0);
            self.tools_box.pack_start(&label, false, false, 8);
        } else {
            let label = Label::new(Some("No side tools for this document type."));
            label.set_xalign(0.0);
            self.tools_box.pack_start(&label, false, false, 8);
        }
        if self.data.tools_visible.get() {
            self.tools_box.show_all();
            if !self.data.kind.get().is_image() {
                self.info_actions.set_visible(false);
            }
        }
    }

    fn build_image_tools(&self) {
        let header = Label::new(Some("Image tools"));
        header.set_xalign(0.0);
        header.style_context().add_class("viewer-section-title");
        self.tools_box.pack_start(&header, false, false, 4);

        let status = Label::new(Some(
            "Non-destructive: the source file is never changed. Edits apply to Save copy.",
        ));
        status.set_line_wrap(true);
        status.set_xalign(0.0);
        status.style_context().add_class("viewer-panel-hint");
        self.tools_box.pack_start(&status, false, false, 4);

        for (key, label) in [
            ("brightness", "Brightness"),
            ("contrast", "Contrast"),
            ("saturation", "Saturation"),
            ("sharpness", "Sharpness"),
            ("shadows", "Shadows"),
        ] {
            let row = Box::new(Orientation::Horizontal, 6);
            let name = Label::new(Some(label));
            name.set_width_request(78);
            name.set_xalign(0.0);
            let slider = Scale::with_range(Orientation::Horizontal, -100.0, 100.0, 1.0);
            slider.set_hexpand(true);
            slider.set_value(f64::from({
                let edit = self.data.edit.borrow();
                match key {
                    "brightness" => edit.brightness,
                    "contrast" => edit.contrast,
                    "saturation" => edit.saturation,
                    "sharpness" => edit.sharpness,
                    _ => edit.shadows,
                }
            }));
            slider.set_draw_value(true);
            slider.set_value_pos(gtk::PositionType::Right);
            slider.set_digits(0);
            let st = self.clone();
            slider.connect_value_changed(move |scale| {
                st.set_image_edit(key, scale.value().round() as i32);
            });
            row.pack_start(&name, false, false, 0);
            row.pack_start(&slider, true, true, 0);
            self.tools_box.pack_start(&row, false, false, 2);
        }

        let reset_filters = tool_button("Reset filters", "Reset brightness, contrast and colour adjustments");
        let st = self.clone();
        reset_filters.connect_clicked(move |_| {
            *st.data.edit.borrow_mut() = ImageEdit::default();
            st.apply_image_edits();
            st.refresh_tools_panel();
        });
        self.tools_box.pack_start(&reset_filters, false, false, 4);

        self.tools_box
            .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);

        let crop_label = section_label("Crop");
        self.tools_box.pack_start(&crop_label, false, false, 4);
        let crop_btn = tool_button(
            if self.data.crop_mode.get() { "Cancel crop" } else { "Crop image" },
            "Drag a crop frame on the image, then save a copy",
        );
        let st = self.clone();
        crop_btn.connect_clicked(move |_| {
            if st.data.pixbuf.borrow().is_none() {
                return;
            }
            let enable = !st.data.crop_mode.get();
            st.data.crop_mode.set(enable);
            st.data.paint_mode.set(false);
            if enable {
                st.data.crop_rect.set((0.1, 0.1, 0.8, 0.8));
            }
            st.refresh_tools_panel();
            st.canvas.queue_draw();
        });
        self.tools_box.pack_start(&crop_btn, false, false, 2);
        let crop_save = tool_button("Save cropped copy…", "Save the crop and view transforms to a new image");
        crop_save.set_sensitive(self.data.crop_mode.get());
        let st = self.clone();
        crop_save.connect_clicked(move |_| st.save_image_copy());
        self.tools_box.pack_start(&crop_save, false, false, 2);

        self.tools_box
            .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);

        let paint_label = section_label("Paint");
        self.tools_box.pack_start(&paint_label, false, false, 4);
        let paint_btn = tool_button(
            if self.data.paint_mode.get() { "Stop painting" } else { "Paint on image" },
            "Draw freehand strokes; they are burned into the exported copy",
        );
        let st = self.clone();
        paint_btn.connect_clicked(move |_| {
            if st.data.pixbuf.borrow().is_none() {
                return;
            }
            if st.data.rotation.get().rem_euclid(4) != 0 || st.data.flip_h.get() || st.data.flip_v.get() {
                show_message(
                    &st.window,
                    "Paint unavailable",
                    "Reset rotation and flips before painting on the image.",
                    MessageType::Info,
                );
                return;
            }
            let enable = !st.data.paint_mode.get();
            st.data.paint_mode.set(enable);
            st.data.crop_mode.set(false);
            st.refresh_tools_panel();
            st.canvas.queue_draw();
        });
        self.tools_box.pack_start(&paint_btn, false, false, 2);

        let color_row = Box::new(Orientation::Horizontal, 6);
        let color_label = Label::new(Some("Colour"));
        color_label.set_xalign(0.0);
        let color = gdk::RGBA::new(228.0 / 255.0, 87.0 / 255.0, 46.0 / 255.0, 1.0);
        let color_button = ColorButton::with_rgba(&color);
        let st = self.clone();
        color_button.connect_color_set(move |button| {
            st.data.paint_color.set(rgba_from_rgba(&button.rgba()));
        });
        color_row.pack_start(&color_label, false, false, 0);
        color_row.pack_start(&color_button, false, false, 0);
        self.tools_box.pack_start(&color_row, false, false, 2);

        let width_row = Box::new(Orientation::Horizontal, 6);
        let width_label = Label::new(Some("Width"));
        width_label.set_xalign(0.0);
        let width_scale = Scale::with_range(Orientation::Horizontal, 1.0, 24.0, 1.0);
        width_scale.set_hexpand(true);
        width_scale.set_draw_value(true);
        width_scale.set_value(f64::from(self.data.paint_width.get()));
        let st = self.clone();
        width_scale.connect_value_changed(move |scale| {
            st.data.paint_width.set(scale.value() as f32);
        });
        width_row.pack_start(&width_label, false, false, 0);
        width_row.pack_start(&width_scale, true, true, 0);
        self.tools_box.pack_start(&width_row, false, false, 2);

        let paint_buttons = Box::new(Orientation::Horizontal, 6);
        let undo_stroke = tool_button("Undo stroke", "Remove the last paint stroke");
        let st = self.clone();
        undo_stroke.connect_clicked(move |_| {
            st.data.paint_strokes.borrow_mut().pop();
            st.apply_image_edits();
        });
        let clear_paint = tool_button("Clear paint", "Remove all paint strokes");
        let st = self.clone();
        clear_paint.connect_clicked(move |_| {
            st.data.paint_strokes.borrow_mut().clear();
            st.data.paint_current.borrow_mut().clear();
            st.apply_image_edits();
        });
        paint_buttons.pack_start(&undo_stroke, false, false, 0);
        paint_buttons.pack_start(&clear_paint, false, false, 0);
        self.tools_box.pack_start(&paint_buttons, false, false, 2);

        self.tools_box
            .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);
        let save = tool_button("Save copy…", "Save edits, crop and view transforms to a new image");
        let st = self.clone();
        save.connect_clicked(move |_| st.save_image_copy());
        self.tools_box.pack_start(&save, false, false, 2);
        let reset_all = tool_button("Reset all edits", "Reset filters, paint and crop");
        let st = self.clone();
        reset_all.connect_clicked(move |_| st.reset_image_edits());
        self.tools_box.pack_start(&reset_all, false, false, 2);
    }

    fn build_pdf_tools(&self) {
        let header = Box::new(Orientation::Horizontal, 6);
        let title = Label::new(Some("PDF tools"));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.style_context().add_class("viewer-section-title");
        let dirty = Label::new(Some(if self.data.dirty.get() {
            "Edited working copy"
        } else {
            "Original unchanged"
        }));
        dirty.style_context().add_class("viewer-panel-hint");
        header.pack_start(&title, true, true, 0);
        header.pack_start(&dirty, false, false, 0);
        self.tools_box.pack_start(&header, false, false, 4);

        let history = Box::new(Orientation::Horizontal, 6);
        let undo = tool_button("Undo", "Undo the last PDF edit");
        undo.set_sensitive(self.data.undo_available.get() || self.data.dirty.get());
        let st = self.clone();
        undo.connect_clicked(move |_| st.pdf_undo());
        let redo = tool_button("Redo", "Redo the last undone PDF edit");
        redo.set_sensitive(self.data.redo_available.get());
        let st = self.clone();
        redo.connect_clicked(move |_| st.pdf_redo());
        let save = tool_button("Save copy…", "Save the working copy as a new PDF; the original is never changed");
        let st = self.clone();
        save.connect_clicked(move |_| st.save_pdf_copy());
        history.pack_start(&undo, false, false, 0);
        history.pack_start(&redo, false, false, 0);
        history.pack_start(&save, false, false, 0);
        self.tools_box.pack_start(&history, false, false, 4);

        let hint = Label::new(Some(
            "Edits run through finn-doc-engine (PdfCraft/CraftLibs) on a working copy. Save copy writes a new file.",
        ));
        hint.set_line_wrap(true);
        hint.set_xalign(0.0);
        hint.style_context().add_class("viewer-panel-hint");
        self.tools_box.pack_start(&hint, false, false, 4);
        self.tools_box
            .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);

        self.tools_box
            .pack_start(&section_label("Annotation tool"), false, false, 4);
        let tools = ComboBoxText::new();
        for tool in PdfTool::all() {
            tools.append_text(tool.label());
        }
        let active_index = PdfTool::all()
            .iter()
            .position(|tool| *tool == self.data.pdf_tool.get())
            .unwrap_or(0) as i32;
        tools.set_active(Some(active_index as u32));
        let st = self.clone();
        tools.connect_changed(move |combo| {
            if let Some(index) = combo.active() {
                let all = PdfTool::all();
                if let Some(tool) = all.get(index as usize) {
                    st.data.pdf_tool.set(*tool);
                    st.data.drag_start.set(None);
                    st.data.drag_current.set(None);
                    st.update_nav_controls();
                    st.canvas.queue_draw();
                }
            }
        });
        self.tools_box.pack_start(&tools, false, false, 2);

        let color_row = Box::new(Orientation::Horizontal, 6);
        let color_label = Label::new(Some("Colour"));
        color_label.set_xalign(0.0);
        let (r, g, b, _) = self.data.annotation_color.get();
        let color = gdk::RGBA::new(
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
            1.0,
        );
        let color_button = ColorButton::with_rgba(&color);
        let st = self.clone();
        color_button.connect_color_set(move |button| {
            st.data.annotation_color.set(rgba_from_rgba(&button.rgba()));
        });
        color_row.pack_start(&color_label, false, false, 0);
        color_row.pack_start(&color_button, false, false, 0);
        self.tools_box.pack_start(&color_row, false, false, 2);

        let tip = Label::new(Some(match self.data.pdf_tool.get() {
            PdfTool::Select => "Drag across text boxes to select text; Ctrl+C copies it.",
            PdfTool::Note => "Click on the page to place a note.",
            PdfTool::Ink => "Drag to draw a freehand stroke.",
            PdfTool::Redact => "Drag rectangles on the page, then press Apply redaction.",
            PdfTool::Signature => "Drag the signature area on the page, then draw your signature.",
            _ => "Drag a rectangle on the page to place the annotation.",
        }));
        tip.set_line_wrap(true);
        tip.set_xalign(0.0);
        tip.style_context().add_class("viewer-panel-hint");
        self.tools_box.pack_start(&tip, false, false, 4);

        let apply_redact = tool_button(
            &format!("Apply redaction… ({} marks)", self.data.redact_marks.borrow().len()),
            "Apply marked redaction areas to a new PDF copy",
        );
        apply_redact.set_sensitive(!self.data.redact_marks.borrow().is_empty());
        let st = self.clone();
        apply_redact.connect_clicked(move |_| st.pdf_apply_redactions());
        self.tools_box.pack_start(&apply_redact, false, false, 2);

        self.tools_box
            .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);
        self.tools_box.pack_start(&section_label("Pages"), false, false, 4);
        let page_grid = gtk::Grid::new();
        page_grid.set_column_spacing(6);
        page_grid.set_row_spacing(6);
        let rotate_left = tool_button("↺ Rotate left", "Rotate the current page left");
        let rotate_right = tool_button("↻ Rotate right", "Rotate the current page right");
        let delete_page = tool_button("Delete page", "Delete the current page from the working copy");
        let move_up = tool_button("Move up", "Move the current page one position up");
        let move_down = tool_button("Move down", "Move the current page one position down");
        let insert_blank = tool_button("Insert blank", "Insert a blank page after the current page");
        let insert_file = tool_button("Insert pages…", "Insert pages from another PDF after the current page");
        let extract = tool_button("Extract pages…", "Extract selected pages to a new PDF");
        let swap = tool_button("Swap pages…", "Swap two pages in the working copy");
        page_grid.attach(&rotate_left, 0, 0, 1, 1);
        page_grid.attach(&rotate_right, 1, 0, 1, 1);
        page_grid.attach(&delete_page, 0, 1, 1, 1);
        page_grid.attach(&swap, 1, 1, 1, 1);
        page_grid.attach(&move_up, 0, 2, 1, 1);
        page_grid.attach(&move_down, 1, 2, 1, 1);
        page_grid.attach(&insert_blank, 0, 3, 1, 1);
        page_grid.attach(&insert_file, 1, 3, 1, 1);
        page_grid.attach(&extract, 0, 4, 2, 1);
        self.tools_box.pack_start(&page_grid, false, false, 2);
        let st = self.clone();
        rotate_left.connect_clicked(move |_| st.rotate(-1));
        let st = self.clone();
        rotate_right.connect_clicked(move |_| st.rotate(1));
        let st = self.clone();
        delete_page.connect_clicked(move |_| st.pdf_delete_page());
        let st = self.clone();
        move_up.connect_clicked(move |_| st.pdf_move_page(-1));
        let st = self.clone();
        move_down.connect_clicked(move |_| st.pdf_move_page(1));
        let st = self.clone();
        insert_blank.connect_clicked(move |_| st.pdf_insert_blank());
        let st = self.clone();
        insert_file.connect_clicked(move |_| st.pdf_insert_file());
        let st = self.clone();
        extract.connect_clicked(move |_| st.pdf_extract_pages());
        let st = self.clone();
        swap.connect_clicked(move |_| st.pdf_swap_pages());

        self.tools_box
            .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);
        self.tools_box
            .pack_start(&section_label("Document"), false, false, 4);
        let metadata = tool_button("Metadata…", "Edit title, author, subject and keywords");
        let watermark = tool_button("Watermark…", "Add a text watermark");
        let compress = tool_button("Compress copy…", "Create a reduced copy without changing the working copy");
        let protect = tool_button("Protected copy…", "Create a password-protected copy");
        let merge = tool_button("Merge PDFs…", "Merge PDFs into a new file based on this working copy");
        let forms = tool_button("Form fields…", "View and fill PDF form fields");
        let form_reset = tool_button("Reset form fields", "Reset filled PDF form fields");
        let page_numbers = tool_button("Page numbers…", "Add page numbers to the working copy");
        let crop_page = tool_button("Crop page…", "Set the crop box of the current page");
        let delete_annot = tool_button("Copy selected text", "Copy the selected text boxes to the clipboard");
        for button in [
            &metadata,
            &watermark,
            &compress,
            &protect,
            &merge,
            &forms,
            &form_reset,
            &page_numbers,
            &crop_page,
            &delete_annot,
        ] {
            self.tools_box.pack_start(button, false, false, 2);
        }
        let st = self.clone();
        metadata.connect_clicked(move |_| st.pdf_metadata_dialog());
        let st = self.clone();
        watermark.connect_clicked(move |_| st.pdf_watermark_dialog());
        let st = self.clone();
        compress.connect_clicked(move |_| st.pdf_compress_copy());
        let st = self.clone();
        protect.connect_clicked(move |_| st.pdf_protected_copy());
        let st = self.clone();
        merge.connect_clicked(move |_| st.pdf_merge_dialog());
        let st = self.clone();
        forms.connect_clicked(move |_| st.pdf_forms_dialog());
        let st = self.clone();
        form_reset.connect_clicked(move |_| {
            st.pdf_direct_tool("form.reset", json!({}));
        });
        let st = self.clone();
        page_numbers.connect_clicked(move |_| st.pdf_page_numbers_dialog());
        let st = self.clone();
        crop_page.connect_clicked(move |_| st.pdf_crop_page_dialog());
        let st = self.clone();
        delete_annot.connect_clicked(move |_| st.copy_selection());

        let annotations = self.data.annotations.borrow().clone();
        if !annotations.is_empty() {
            self.tools_box
                .pack_start(&gtk::Separator::new(Orientation::Horizontal), false, false, 8);
            self.tools_box
                .pack_start(&section_label("Annotations"), false, false, 4);
            for (index, comment) in annotations.iter().take(80).enumerate() {
                let row = Box::new(Orientation::Horizontal, 6);
                let page = comment["page"].as_u64().unwrap_or(1);
                let kind = comment["type"].as_str().unwrap_or("annotation");
                let contents = comment["contents"].as_str().unwrap_or("");
                let text = if contents.is_empty() {
                    format!("Page {page}: {kind}")
                } else {
                    format!("Page {page}: {kind} · {contents}")
                };
                let label = Label::new(Some(&text));
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_max_width_chars(30);
                label.set_tooltip_text(Some(&text));
                label.set_hexpand(true);
                let remove = tool_button("×", "Delete this annotation");
                let st = self.clone();
                let comment_clone = comment.clone();
                remove.connect_clicked(move |_| st.pdf_delete_annotation(&comment_clone));
                row.pack_start(&label, true, true, 0);
                row.pack_start(&remove, false, false, 0);
                self.tools_box.pack_start(&row, false, false, 2);
                let _ = index;
            }
        }
    }

    fn pdf_direct_tool(&self, name: &str, args: Value) -> bool {
        if !self.settings_action_enabled() {
            return false;
        }
        match self.engine.borrow_mut().tool(name, args) {
            Ok(_) => {
                self.after_engine_mutation();
                true
            }
            Err(error) => {
                show_message(&self.window, "PDF edit failed", &error, MessageType::Error);
                false
            }
        }
    }

    fn pdf_undo(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        match self.engine.borrow_mut().undo() {
            Ok(result) => {
                self.data.dirty.set(as_bool_dirty(&result) || self.data.dirty.get());
                self.data.undo_available.set(undo_label(&result).is_some());
                self.data.redo_available.set(redo_label(&result).is_some());
                self.after_engine_mutation();
            }
            Err(error) => show_message(&self.window, "Undo failed", &error, MessageType::Info),
        }
    }

    fn pdf_redo(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        match self.engine.borrow_mut().redo() {
            Ok(result) => {
                self.data.dirty.set(as_bool_dirty(&result) || self.data.dirty.get());
                self.data.undo_available.set(undo_label(&result).is_some());
                self.data.redo_available.set(redo_label(&result).is_some());
                self.after_engine_mutation();
            }
            Err(error) => show_message(&self.window, "Redo failed", &error, MessageType::Info),
        }
    }

    fn save_pdf_copy(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let original = self.data.path.borrow().clone();
        let suggestion = file_stem_suggestion(&original, "-edited", "pdf");
        let Some(target) = choose_save_file(
            &self.window,
            "Save PDF copy",
            &suggestion,
            &["pdf"],
        ) else {
            return;
        };
        if let Some(ref orig) = original {
            if same_file(orig, &target) {
                show_message(
                    &self.window,
                    "Original file protected",
                    "The opened PDF is never overwritten. Choose a different file name.",
                    MessageType::Info,
                );
                return;
            }
        }
        let target_text = target.to_string_lossy().to_string();
        let target_is_copy = {
            let engine = self.engine.borrow();
            !engine.open_path.is_empty() && Path::new(&engine.open_path) == target
        };
        match self.engine.borrow_mut().save(&target_text, target_is_copy) {
            Ok(_) => {
                self.data.dirty.set(false);
                self.data.undo_available.set(false);
                self.data.redo_available.set(false);
                let _ = self.engine.borrow_mut().info();
                self.after_engine_mutation_keep_dirty();
                show_message(
                    &self.window,
                    "PDF copy saved",
                    &format!("Saved a new copy to {}", target.display()),
                    MessageType::Info,
                );
            }
            Err(error) => show_message(&self.window, "Save failed", &error, MessageType::Error),
        }
    }

    fn after_engine_mutation_keep_dirty(&self) {
        self.data.page_texts.borrow_mut().clear();
        self.data.selected_boxes.borrow_mut().clear();
        if !self.data.read_only.get() {
            let mut engine = self.engine.borrow_mut();
            if let Ok(result) = engine.tool("annot.list", json!({})) {
                *self.data.annotations.borrow_mut() = result["comments"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
            if let Ok(result) = engine.tool("form.fields", json!({})) {
                *self.data.form_fields.borrow_mut() = result["fields"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            }
        }
        self.refresh_sidebar();
        self.refresh_tools_panel();
        self.update_info_card();
        self.render_engine_pages();
    }

    fn pdf_delete_page(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let count = self.data.pages.borrow().len();
        if count <= 1 {
            show_message(&self.window, "Cannot delete", "A PDF must keep at least one page.", MessageType::Info);
            return;
        }
        let page = self.data.current_page.get();
        self.pdf_direct_tool("page.delete", json!({"pages": [page + 1]}));
    }

    fn pdf_move_page(&self, delta: isize) {
        if !self.settings_action_enabled() {
            return;
        }
        let count = self.data.pages.borrow().len();
        let current = self.data.current_page.get() as isize;
        let target = current + delta;
        if target < 0 || target >= count as isize {
            return;
        }
        if self.pdf_direct_tool(
            "page.move",
            json!({"pages": [current + 1], "to": target + 1}),
        ) {
            self.data.current_page.set(target as usize);
            self.render_engine_pages();
        }
    }

    fn pdf_insert_blank(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let page = self.data.current_page.get();
        self.pdf_direct_tool("page.insert_blank", json!({"at": page + 1}));
    }

    fn pdf_insert_file(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let paths = choose_open_files(&self.window, "Insert PDF pages", "PDF documents", &["pdf"], false);
        let Some(source) = paths.first() else {
            return;
        };
        let at = self.data.current_page.get() + 1;
        if self.pdf_direct_tool(
            "page.insert_file",
            json!({"path": source.to_string_lossy(), "at": at}),
        ) {}
    }

    fn pdf_extract_pages(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let count = self.data.pages.borrow().len();
        let Some(input) = ask_text(
            &self.window,
            "Extract pages",
            &format!("Pages from 1 to {count} (example: 1-2,4):"),
            &(self.data.current_page.get() + 1).to_string(),
        ) else {
            return;
        };
        let Some(pages) = parse_page_list(&input, count) else {
            show_message(&self.window, "Extract pages", "Enter pages in ascending order, for example 1-2,4.", MessageType::Info);
            return;
        };
        let suggestion = file_stem_suggestion(&self.data.path.borrow(), "-extract", "pdf");
        let Some(target) = choose_save_file(&self.window, "Save extracted pages", &suggestion, &["pdf"]) else {
            return;
        };
        if let Some(ref orig) = *self.data.path.borrow() {
            if same_file(orig, &target) {
                show_message(&self.window, "Extract pages", "The opened PDF is never modified. Choose a different file.", MessageType::Info);
                return;
            }
        }
        let wire: Vec<u32> = pages.iter().map(|page| (*page + 1) as u32).collect();
        match self.engine.borrow_mut().tool(
            "page.extract",
            json!({"pages": wire, "out": target.to_string_lossy()}),
        ) {
            Ok(_) => show_message(
                &self.window,
                "Pages extracted",
                &format!("Saved {} page(s) to {}", pages.len(), target.display()),
                MessageType::Info,
            ),
            Err(error) => show_message(&self.window, "Extract failed", &error, MessageType::Error),
        }
    }

    fn pdf_swap_pages(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let count = self.data.pages.borrow().len();
        let first = self.data.current_page.get() + 1;
        let Some(values) = ask_fields(
            &self.window,
            "Swap pages",
            &[
                ("First page", &first.to_string()),
                ("Second page", &(first + 1).min(count).to_string()),
            ],
        ) else {
            return;
        };
        let Ok(mut a) = values[0].trim().parse::<usize>() else {
            return;
        };
        let Ok(mut b) = values[1].trim().parse::<usize>() else {
            return;
        };
        if a == 0 || b == 0 || a > count || b > count || a == b {
            show_message(&self.window, "Swap pages", "Enter two different valid page numbers.", MessageType::Info);
            return;
        }
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        let first_result = self.engine.borrow_mut().tool(
            "page.move",
            json!({"pages": [b], "to": a}),
        );
        if let Err(error) = first_result {
            show_message(&self.window, "Swap failed", &error, MessageType::Error);
            return;
        }
        if let Err(error) = self.engine.borrow_mut().tool(
            "page.move",
            json!({"pages": [a + 1], "to": b}),
        ) {
            show_message(&self.window, "Swap failed", &error, MessageType::Error);
            return;
        }
        self.after_engine_mutation();
    }

    fn pdf_metadata_dialog(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let doc = self.engine.borrow().doc.clone();
        let fields = [
            ("Title", doc["title"].as_str().unwrap_or("")),
            ("Author", doc["author"].as_str().unwrap_or("")),
            ("Subject", doc["subject"].as_str().unwrap_or("")),
            ("Keywords", doc["keywords"].as_str().unwrap_or("")),
            ("Creator", doc["creator"].as_str().unwrap_or("")),
            ("Producer", doc["producer"].as_str().unwrap_or("")),
        ];
        let Some(values) = ask_fields(&self.window, "Document metadata", &fields) else {
            return;
        };
        let keys = ["Title", "Author", "Subject", "Keywords", "Creator", "Producer"];
        let mut changed = false;
        for ((_, initial), (key, value)) in fields.iter().zip(keys.iter().zip(values.iter())) {
            if initial != value {
                if let Err(error) = self.engine.borrow_mut().tool(
                    "doc.set_info",
                    json!({"key": key, "value": value}),
                ) {
                    show_message(&self.window, "Metadata failed", &error, MessageType::Error);
                    return;
                }
                changed = true;
            }
        }
        if changed {
            self.after_engine_mutation();
        }
    }

    fn pdf_watermark_dialog(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let Some(text) = ask_text(&self.window, "Watermark", "Watermark text:", "") else {
            return;
        };
        if text.trim().is_empty() {
            show_message(&self.window, "Watermark", "Watermark text is empty.", MessageType::Info);
            return;
        }
        self.pdf_direct_tool("doc.watermark", json!({"text": text.trim()}));
    }

    fn pdf_compress_copy(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let suggestion = file_stem_suggestion(&self.data.path.borrow(), "-compressed", "pdf");
        let Some(target) = choose_save_file(&self.window, "Save compressed copy", &suggestion, &["pdf"]) else {
            return;
        };
        if let Some(ref orig) = *self.data.path.borrow() {
            if same_file(orig, &target) {
                show_message(&self.window, "Compress copy", "The opened PDF is never modified. Choose a different file.", MessageType::Info);
                return;
            }
        }
        let target_text = target.to_string_lossy().to_string();
        let result = self.engine.borrow_mut().tool("doc.reduce", json!({"path": target_text}));
        match result {
            Ok(value) if value["written"].as_bool().unwrap_or(false) && target.is_file() => {
                show_message(
                    &self.window,
                    "Compressed copy saved",
                    &format!("Saved the compressed copy to {}", target.display()),
                    MessageType::Info,
                );
            }
            _ => {
                let count = self.data.pages.borrow().len();
                let all: Vec<u32> = (1..=count as u32).collect();
                match self.engine.borrow_mut().tool(
                    "page.extract",
                    json!({"pages": all, "out": target_text}),
                ) {
                    Ok(_) => show_message(
                        &self.window,
                        "Copy saved",
                        &format!("Saved the working copy to {}", target.display()),
                        MessageType::Info,
                    ),
                    Err(error) => show_message(&self.window, "Compress failed", &error, MessageType::Error),
                }
            }
        }
    }

    fn export_working_copy_to(&self, target: &Path) -> Result<(), String> {
        let count = self.data.pages.borrow().len();
        let all: Vec<u32> = (1..=count as u32).collect();
        self.engine.borrow_mut().tool(
            "page.extract",
            json!({"pages": all, "out": target.to_string_lossy()}),
        )?;
        Ok(())
    }

    fn pdf_protected_copy(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let Some(values) = ask_fields(
            &self.window,
            "Protected copy",
            &[("User password (to open)", ""), ("Owner password (permissions)", "")],
        ) else {
            return;
        };
        if values[0].is_empty() || values[1].is_empty() {
            show_message(&self.window, "Protected copy", "Enter both a user and an owner password.", MessageType::Info);
            return;
        }
        let suggestion = file_stem_suggestion(&self.data.path.borrow(), "-protected", "pdf");
        let Some(target) = choose_save_file(&self.window, "Save protected copy", &suggestion, &["pdf"]) else {
            return;
        };
        if let Some(ref orig) = *self.data.path.borrow() {
            if same_file(orig, &target) {
                show_message(&self.window, "Protected copy", "The opened PDF is never modified. Choose a different file.", MessageType::Info);
                return;
            }
        }
        let temp_dir = std::env::temp_dir().join(format!(
            "finn-rust-protect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        if let Err(error) = fs::create_dir_all(&temp_dir) {
            show_message(&self.window, "Protected copy", &format!("A temporary workspace could not be created: {error}"), MessageType::Error);
            return;
        }
        let base = temp_dir.join("protect-base.pdf");
        if let Err(error) = self.export_working_copy_to(&base) {
            let _ = fs::remove_dir_all(&temp_dir);
            show_message(&self.window, "Protected copy", &error, MessageType::Error);
            return;
        }
        let result = (|| -> Result<(), String> {
            let mut helper = EngineClient::new();
            let opened = helper.open(&base.to_string_lossy(), "pdf", None);
            if !opened.ok {
                return Err(opened.error);
            }
            helper.tool(
                "doc.protect",
                json!({"open_password": values[0], "permissions_password": values[1]}),
            )?;
            helper.save(&target.to_string_lossy(), false)?;
            helper.close_document();
            Ok(())
        })();
        let _ = fs::remove_dir_all(&temp_dir);
        match result {
            Ok(()) => show_message(
                &self.window,
                "Protected copy saved",
                &format!("Saved the protected copy to {}", target.display()),
                MessageType::Info,
            ),
            Err(error) => show_message(&self.window, "Protected copy failed", &error, MessageType::Error),
        }
    }

    fn pdf_merge_dialog(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let sources = choose_open_files(&self.window, "Merge PDFs", "PDF documents", &["pdf"], true);
        if sources.is_empty() {
            return;
        }
        let suggestion = file_stem_suggestion(&self.data.path.borrow(), "-merged", "pdf");
        let Some(target) = choose_save_file(&self.window, "Save merged PDF", &suggestion, &["pdf"]) else {
            return;
        };
        if let Some(ref orig) = *self.data.path.borrow() {
            if same_file(orig, &target) {
                show_message(&self.window, "Merge PDFs", "The opened PDF is never modified. Choose a different file.", MessageType::Info);
                return;
            }
        }
        let temp_dir = std::env::temp_dir().join(format!(
            "finn-rust-merge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        if let Err(error) = fs::create_dir_all(&temp_dir) {
            show_message(&self.window, "Merge PDFs", &format!("A temporary workspace could not be created: {error}"), MessageType::Error);
            return;
        }
        let base = temp_dir.join("merge-base.pdf");
        let mut count = 0usize;
        let result = (|| -> Result<(), String> {
            self.export_working_copy_to(&base)?;
            let mut helper = EngineClient::new();
            let opened = helper.open(&base.to_string_lossy(), "pdf", None);
            if !opened.ok {
                return Err(opened.error);
            }
            count = opened.pages.len();
            for source in &sources {
                if same_file(source, &target) {
                    return Err("The merged PDF would overwrite one of its inputs.".into());
                }
                let value = helper.tool(
                    "page.insert_file",
                    json!({"path": source.to_string_lossy(), "at": count + 1}),
                )?;
                count = value["pages"].as_u64().unwrap_or(count as u64 + 1) as usize;
            }
            helper.save(&target.to_string_lossy(), false)?;
            helper.close_document();
            Ok(())
        })();
        let _ = fs::remove_dir_all(&temp_dir);
        match result {
            Ok(()) => show_message(
                &self.window,
                "Merged PDF saved",
                &format!("Merged {} page(s) into {}", count, target.display()),
                MessageType::Info,
            ),
            Err(error) => show_message(&self.window, "Merge failed", &error, MessageType::Error),
        }
    }

    fn pdf_apply_redactions(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let marks = self.data.redact_marks.borrow().clone();
        if marks.is_empty() {
            show_message(&self.window, "Redaction", "Mark at least one area to redact first.", MessageType::Info);
            return;
        }
        let suggestion = file_stem_suggestion(&self.data.path.borrow(), "-redacted", "pdf");
        let Some(target) = choose_save_file(&self.window, "Save redacted copy", &suggestion, &["pdf"]) else {
            return;
        };
        if let Some(ref orig) = *self.data.path.borrow() {
            if same_file(orig, &target) {
                show_message(&self.window, "Redaction", "The opened PDF is never modified. Choose a different file.", MessageType::Info);
                return;
            }
        }
        let result = (|| -> Result<(), String> {
            for (page, (x, y, w, h)) in &marks {
                self.engine.borrow_mut().tool(
                    "redact.mark",
                    json!({"page": page + 1, "rect": [x, y, x + w, y + h]}),
                )?;
            }
            self.engine.borrow_mut().tool("redact.apply", json!({}))?;
            let _ = self.engine.borrow_mut().info();
            self.engine.borrow_mut().save(&target.to_string_lossy(), false)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.data.redact_marks.borrow_mut().clear();
                self.data.dirty.set(true);
                self.after_engine_mutation();
                show_message(
                    &self.window,
                    "Redacted copy saved",
                    &format!("Saved the redacted copy to {}", target.display()),
                    MessageType::Info,
                );
            }
            Err(error) => show_message(&self.window, "Redaction failed", &error, MessageType::Error),
        }
    }

    fn pdf_forms_dialog(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let fields = self.data.form_fields.borrow().clone();
        if fields.is_empty() {
            show_message(&self.window, "Form fields", "This PDF has no detected form fields.", MessageType::Info);
            return;
        }
        let dialog = Dialog::new();
        dialog.set_title("Form fields");
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.add_button("Cancel", ResponseType::Cancel);
        dialog.add_button("Apply", ResponseType::Accept);
        dialog.set_default_response(ResponseType::Accept);
        let area = dialog.content_area();
        area.set_spacing(6);
        area.set_border_width(14);
        enum FieldWidget {
            Entry(Entry),
            Check(gtk::CheckButton),
            Choice(ComboBoxText, Vec<String>),
        }
        let mut widgets: Vec<(String, FieldWidget)> = Vec::new();
        for field in fields.iter().take(60) {
            let name = field["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            let label_text = field["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(&name);
            let label = Label::new(Some(label_text));
            label.set_xalign(0.0);
            area.pack_start(&label, false, false, 0);
            let kind = field["type"].as_str().unwrap_or("text");
            let value = field["value"].as_str().unwrap_or("");
            if kind == "checkbox" {
                let check = gtk::CheckButton::with_label(if value == "true" || field["checked"].as_bool().unwrap_or(false) { "Checked" } else { "Unchecked" });
                check.set_active(value == "true" || field["checked"].as_bool().unwrap_or(false));
                area.pack_start(&check, false, false, 0);
                widgets.push((name, FieldWidget::Check(check)));
            } else if kind == "choice" || kind == "combo" || kind == "list" {
                let combo = ComboBoxText::new();
                let mut choices = Vec::new();
                if let Some(options) = field["options"].as_array() {
                    for option in options {
                        let text = if let Some(object) = option.as_object() {
                            object
                                .get("value")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .or_else(|| object.get("label").and_then(|v| v.as_str()))
                                .unwrap_or("")
                        } else {
                            option.as_str().unwrap_or("")
                        };
                        combo.append_text(text);
                        choices.push(text.to_string());
                    }
                }
                if choices.is_empty() {
                    choices.push(value.to_string());
                    combo.append_text(value);
                }
                if let Some(index) = choices.iter().position(|choice| choice == value) {
                    combo.set_active(Some(index as u32));
                } else if choices.len() == 1 {
                    combo.set_active(Some(0));
                }
                area.pack_start(&combo, false, false, 0);
                widgets.push((name, FieldWidget::Choice(combo, choices)));
            } else {
                let entry = Entry::new();
                entry.set_text(value);
                area.pack_start(&entry, false, false, 0);
                widgets.push((name, FieldWidget::Entry(entry)));
            }
        }
        area.show_all();
        let accepted = dialog.run() == ResponseType::Accept;
        let mut values = serde_json::Map::new();
        for (name, widget) in widgets {
            let value = match widget {
                FieldWidget::Entry(entry) => Value::String(entry.text().to_string()),
                FieldWidget::Check(check) => Value::Bool(check.is_active()),
                FieldWidget::Choice(combo, choices) => Value::String(
                    combo
                        .active()
                        .and_then(|index| choices.get(index as usize).cloned())
                        .unwrap_or_default(),
                ),
            };
            values.insert(name, value);
        }
        dialog.close();
        if accepted {
            self.pdf_direct_tool("form.fill", json!({"values": Value::Object(values)}));
        }
    }

    fn pdf_page_numbers_dialog(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let Some(values) = ask_fields(
            &self.window,
            "Page numbers",
            &[
                ("Format ({page}, {total}, {pages})", "{page} / {total}"),
                ("Position (top|bottom)-(left|center|right)", "bottom-center"),
                ("Start number", "1"),
            ],
        ) else {
            return;
        };
        let format = values[0].trim();
        let position = values[1].trim().to_lowercase();
        let start: u32 = values[2].trim().parse().unwrap_or(1).max(1);
        if format.is_empty() || !(position.starts_with("top") || position.starts_with("bottom")) {
            show_message(&self.window, "Page numbers", "Enter a format and a position starting with top or bottom.", MessageType::Info);
            return;
        }
        let count = self.data.pages.borrow().len();
        let selected: Vec<u32> = (1..=count as u32).collect();
        let mut text = format.to_string();
        text = text.replace("{page}", "<<1>>");
        text = text.replace("{total}", "<<n>>");
        text = text.replace("{pages}", &selected.len().to_string());
        let side = if position.starts_with("top") { "header_" } else { "footer_" };
        let edge = if position.ends_with("left") {
            "left"
        } else if position.ends_with("right") {
            "right"
        } else {
            "center"
        };
        let mut args = serde_json::Map::new();
        args.insert("pages".into(), json!(selected));
        args.insert(format!("{side}{edge}"), Value::String(text));
        args.insert("font".into(), Value::String("Helvetica".into()));
        args.insert("font_size".into(), json!(10));
        args.insert("start_number".into(), json!(start));
        self.pdf_direct_tool("doc.header_footer", Value::Object(args));
    }

    fn pdf_crop_page_dialog(&self) {
        if !self.settings_action_enabled() {
            return;
        }
        let page = self.data.current_page.get();
        let size = self
            .data
            .pages
            .borrow()
            .get(page)
            .map(|value| format!("{}, {}, {}, {}", 36.0, 36.0, value.width - 36.0, value.height - 36.0))
            .unwrap_or_else(|| "36, 36, 576, 756".into());
        let Some(values) = ask_fields(
            &self.window,
            "Crop page",
            &[("Crop box as x0, y0, x1, y1 (points)", &size)],
        ) else {
            return;
        };
        let numbers: Vec<f64> = values[0]
            .split(',')
            .filter_map(|part| part.trim().parse::<f64>().ok())
            .collect();
        if numbers.len() != 4 || numbers[2] <= numbers[0] || numbers[3] <= numbers[1] {
            show_message(&self.window, "Crop page", "Enter four comma-separated points: x0, y0, x1, y1.", MessageType::Info);
            return;
        }
        self.pdf_direct_tool(
            "page.set_box",
            json!({"pages": [page + 1], "box": "crop", "rect": numbers}),
        );
    }

    fn pdf_delete_annotation(&self, comment: &Value) {
        if !self.settings_action_enabled() {
            return;
        }
        let id = comment["id"].as_str().unwrap_or("");
        let args = if !id.is_empty() {
            json!({"id": id})
        } else {
            json!({
                "page": comment["page"].as_u64().unwrap_or(1),
                "index": comment["index"].as_u64().unwrap_or(0)
            })
        };
        self.pdf_direct_tool("annot.delete", args);
    }
}

fn set_rgba(cr: &gtk::cairo::Context, color: (u8, u8, u8, u8), alpha: f64) {
    cr.set_source_rgba(
        f64::from(color.0) / 255.0,
        f64::from(color.1) / 255.0,
        f64::from(color.2) / 255.0,
        f64::from(color.3) / 255.0 * alpha,
    );
}

fn draw_page_overlay(
    cr: &gtk::cairo::Context,
    data: &ViewerData,
    layout: PageLayout,
    is_current: bool,
) {
    if is_current {
        let selected = data.selected_boxes.borrow();
        if data.selection_page.get() == layout.page {
            for item in selected.iter() {
                cr.rectangle(
                    layout.x + item.x * layout.scale,
                    layout.y + item.y * layout.scale,
                    item.w * layout.scale,
                    item.h * layout.scale,
                );
                set_rgba(cr, (0, 102, 219, 255), 0.22);
                let _ = cr.fill_preserve();
                set_rgba(cr, (0, 102, 219, 255), 0.75);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            }
        }
    }
    if let Some(hit) = data.search_highlight.borrow().as_ref() {
        if hit.page == layout.page {
            if let Some((x, y, w, h)) = hit.rect {
                cr.rectangle(
                    layout.x + x * layout.scale,
                    layout.y + y * layout.scale,
                    w * layout.scale,
                    h * layout.scale,
                );
                set_rgba(cr, (255, 209, 0, 255), 0.45);
                let _ = cr.fill_preserve();
                set_rgba(cr, (184, 134, 11, 255), 0.9);
                cr.set_line_width(1.5);
                let _ = cr.stroke();
            }
        }
    }
    let marks = data.redact_marks.borrow();
    for (page, (x, y, w, h)) in marks.iter() {
        if *page == layout.page {
            cr.rectangle(
                layout.x + x * layout.scale,
                layout.y + y * layout.scale,
                w * layout.scale,
                h * layout.scale,
            );
            set_rgba(cr, (20, 20, 24, 255), 0.72);
            let _ = cr.fill_preserve();
            set_rgba(cr, (220, 60, 60, 255), 0.95);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
        }
    }
    if let (Some((page, x0, y0)), Some((page2, x1, y1))) =
        (data.drag_start.get(), data.drag_current.get())
    {
        if page == layout.page && page2 == layout.page {
            let rx = x0.min(x1);
            let ry = y0.min(y1);
            let rw = (x1 - x0).abs();
            let rh = (y1 - y0).abs();
            let tool = data.pdf_tool.get();
            let accent = if tool == PdfTool::Redact {
                (220, 60, 60, 255)
            } else {
                data.annotation_color.get()
            };
            cr.rectangle(
                layout.x + rx * layout.scale,
                layout.y + ry * layout.scale,
                rw * layout.scale,
                rh * layout.scale,
            );
            set_rgba(cr, accent, 0.18);
            let _ = cr.fill_preserve();
            set_rgba(cr, accent, 0.95);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
        }
    }
    let ink = data.ink_points.borrow();
    if !ink.is_empty() {
        if let Some((page, _, _)) = data.drag_start.get() {
            if page == layout.page {
                cr.new_path();
                for (index, (x, y)) in ink.iter().enumerate() {
                    let sx = layout.x + x * layout.scale;
                    let sy = layout.y + y * layout.scale;
                    if index == 0 {
                        cr.move_to(sx, sy);
                    } else {
                        cr.line_to(sx, sy);
                    }
                }
                set_rgba(cr, data.annotation_color.get(), 0.95);
                cr.set_line_width(2.0);
                cr.set_line_cap(gtk::cairo::LineCap::Round);
                cr.set_line_join(gtk::cairo::LineJoin::Round);
                let _ = cr.stroke();
            }
        }
    }
}

fn draw_canvas(cr: &gtk::cairo::Context, w: f64, h: f64, data: &ViewerData) {
    let dark = preferences::is_dark();
    cr.save().ok();
    rounded_rect_path(cr, 0.0, 0.0, w, h, 12.0);
    if dark {
        cr.set_source_rgba(0.04, 0.05, 0.08, 0.34);
    } else {
        cr.set_source_rgba(0.93, 0.95, 0.98, 0.28);
    }
    let _ = cr.fill();
    cr.restore().ok();

    if data.kind.get().is_image() {
        let Some(pixbuf) = data
            .rendered
            .borrow()
            .clone()
            .or_else(|| data.pixbuf.borrow().clone())
        else {
            return;
        };
        let iw = f64::from(pixbuf.width());
        let ih = f64::from(pixbuf.height());
        let scale = image_scale_for(data, w, h);
        let px = data.pan_x.get();
        let py = data.pan_y.get();
        let turns = data.rotation.get().rem_euclid(4);
        let flip_x = if data.flip_h.get() { -1.0 } else { 1.0 };
        let flip_y = if data.flip_v.get() { -1.0 } else { 1.0 };
        cr.save().ok();
        cr.translate(w * 0.5 + px, h * 0.5 + py);
        cr.scale(flip_x, flip_y);
        cr.rotate(f64::from(turns) * FRAC_PI_2);
        cr.scale(scale, scale);
        cr.translate(-iw * 0.5, -ih * 0.5);
        cr.set_source_pixbuf(&pixbuf, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();

        if data.crop_mode.get() {
            let (cx, cy, cw, ch) = image_content_rect(data, w, h);
            let (nx, ny, nw, nh) = data.crop_rect.get();
            let rx = cx + f64::from(nx) * cw;
            let ry = cy + f64::from(ny) * ch;
            let rw = f64::from(nw) * cw;
            let rh = f64::from(nh) * ch;
            set_rgba(cr, (0, 0, 0, 255), 0.42);
            cr.rectangle(cx, cy, cw, f64::from(ny.max(0.0)) * ch);
            let _ = cr.fill();
            cr.rectangle(cx, cy + f64::from(ny + nh), cw, ch - f64::from(ny + nh) * ch);
            let _ = cr.fill();
            cr.rectangle(cx, ry, f64::from(nx) * cw, rh);
            let _ = cr.fill();
            cr.rectangle(rx + rw, ry, cw - f64::from(nx + nw) * cw, rh);
            let _ = cr.fill();
            cr.rectangle(rx, ry, rw, rh);
            set_rgba(cr, (0, 102, 219, 255), 0.0);
            cr.set_source_rgba(0.0, 0.4, 0.86, 1.0);
            cr.set_line_width(2.0);
            let _ = cr.stroke();
        }
        let strokes = data.paint_strokes.borrow();
        let current = data.paint_current.borrow();
        if !strokes.is_empty() || !current.is_empty() {
            let (cx, cy, cw, ch) = image_content_rect(data, w, h);
            let draw_stroke = |points: &[(f32, f32)], color: (u8, u8, u8, u8), width: f32| {
                if points.len() < 2 {
                    return;
                }
                cr.new_path();
                for (index, (nx, ny)) in points.iter().enumerate() {
                    let sx = cx + f64::from(*nx) * cw;
                    let sy = cy + f64::from(*ny) * ch;
                    if index == 0 {
                        cr.move_to(sx, sy);
                    } else {
                        cr.line_to(sx, sy);
                    }
                }
                set_rgba(cr, color, 0.92);
                let scale_factor = if pixbuf.width() > 0 {
                    cw / f64::from(pixbuf.width())
                } else {
                    1.0
                };
                cr.set_line_width((f64::from(width) * scale_factor * scale).max(1.0));
                cr.set_line_cap(gtk::cairo::LineCap::Round);
                cr.set_line_join(gtk::cairo::LineJoin::Round);
                let _ = cr.stroke();
            };
            for stroke in strokes.iter() {
                draw_stroke(
                    &stroke.points,
                    (stroke.color[0], stroke.color[1], stroke.color[2], stroke.color[3]),
                    stroke.width,
                );
            }
            let color = data.paint_color.get();
            draw_stroke(&current, color, data.paint_width.get());
        }
    } else if data.kind.get().is_paged() {
        let layouts = layout_engine_pages(data, w, h);
        *data.page_layouts.borrow_mut() = layouts.clone();
        let images = data.page_images.borrow();
        for layout in layouts {
            cr.save().ok();
            set_rgba(cr, (0, 0, 0, 255), 0.12);
            rounded_rect_path(cr, layout.x - 1.0, layout.y + 2.0, layout.w + 2.0, layout.h, 4.0);
            let _ = cr.fill();
            cr.restore().ok();
            cr.rectangle(layout.x, layout.y, layout.w, layout.h);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.fill();
            if let Some((_, pixbuf)) = images.iter().find(|(page, _)| *page == layout.page) {
                cr.save().ok();
                cr.translate(layout.x, layout.y);
                cr.scale(
                    layout.w / f64::from(pixbuf.width()),
                    layout.h / f64::from(pixbuf.height()),
                );
                cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
                let _ = cr.paint();
                cr.restore().ok();
            }
            cr.rectangle(layout.x, layout.y, layout.w, layout.h);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.10);
            cr.set_line_width(0.8);
            let _ = cr.stroke();
            draw_page_overlay(cr, data, layout, true);
        }
    }
}

fn page_point_from_screen(
    data: &ViewerData,
    w: f64,
    h: f64,
    x: f64,
    y: f64,
) -> Option<(usize, f64, f64, PageLayout)> {
    let layouts = layout_engine_pages(data, w, h);
    for layout in layouts {
        if x >= layout.x && x <= layout.x + layout.w && y >= layout.y && y <= layout.y + layout.h {
            return Some((
                layout.page,
                (x - layout.x) / layout.scale,
                (y - layout.y) / layout.scale,
                layout,
            ));
        }
    }
    None
}

fn signature_pad_dialog(parent: &gtk::Window) -> Option<PathBuf> {
    let dialog = Dialog::new();
    dialog.set_title("Draw signature");
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.add_button("Cancel", ResponseType::Cancel);
    dialog.add_button("Clear", ResponseType::No);
    dialog.add_button("Use signature", ResponseType::Accept);
    dialog.set_default_response(ResponseType::Accept);
    let area = dialog.content_area();
    area.set_spacing(8);
    area.set_border_width(14);
    let hint = Label::new(Some("Draw with the mouse inside the box, then press Use signature."));
    hint.set_xalign(0.0);
    area.pack_start(&hint, false, false, 0);
    let drawing = DrawingArea::new();
    drawing.set_size_request(420, 150);
    drawing.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::BUTTON1_MOTION_MASK,
    );
    let strokes: Rc<RefCell<Vec<Vec<(f32, f32)>>>> = Rc::new(RefCell::new(Vec::new()));
    let drawing_down: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let strokes_draw = strokes.clone();
    drawing.connect_draw(move |w, cr| {
        let width = f64::from(w.allocated_width());
        let height = f64::from(w.allocated_height());
        cr.set_source_rgb(1.0, 1.0, 1.0);
        let _ = cr.paint();
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.9);
        cr.set_line_width(3.0);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        for stroke in strokes_draw.borrow().iter() {
            cr.new_path();
            for (index, (nx, ny)) in stroke.iter().enumerate() {
                let x = f64::from(*nx) * width;
                let y = f64::from(*ny) * height;
                if index == 0 {
                    cr.move_to(x, y);
                } else {
                    cr.line_to(x, y);
                }
            }
            let _ = cr.stroke();
        }
        glib::Propagation::Proceed
    });
    let strokes_press = strokes.clone();
    let down_press = drawing_down.clone();
    drawing.connect_button_press_event(move |w, event| {
        if event.button() == 1 {
            let width = f64::from(w.allocated_width()).max(1.0);
            let height = f64::from(w.allocated_height()).max(1.0);
            let (x, y) = event.position();
            down_press.set(true);
            strokes_press
                .borrow_mut()
                .push(vec![((x / width) as f32, (y / height) as f32)]);
            w.queue_draw();
        }
        glib::Propagation::Proceed
    });
    let down_release = drawing_down.clone();
    drawing.connect_button_release_event(move |_, _| {
        down_release.set(false);
        glib::Propagation::Proceed
    });
    let strokes_motion = strokes.clone();
    let drawing_motion = drawing.clone();
    let down_motion = drawing_down.clone();
    drawing.connect_motion_notify_event(move |w, event| {
        if !down_motion.get() {
            return glib::Propagation::Proceed;
        }
        let width = f64::from(w.allocated_width()).max(1.0);
        let height = f64::from(w.allocated_height()).max(1.0);
        let (x, y) = event.position();
        if let Some(last) = strokes_motion.borrow_mut().last_mut() {
            last.push(((x / width) as f32, (y / height) as f32));
            drawing_motion.queue_draw();
        }
        glib::Propagation::Proceed
    });
    area.pack_start(&drawing, false, false, 0);
    area.show_all();

    let mut result: Option<PathBuf> = None;
    loop {
        let response = dialog.run();
        match response {
            ResponseType::No => {
                strokes.borrow_mut().clear();
                drawing.queue_draw();
                dialog.hide();
                dialog.show_all();
                continue;
            }
            ResponseType::Accept => {
                let path = std::env::temp_dir().join(format!(
                    "finn-rust-signature-{}-{}.png",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|value| value.as_nanos())
                        .unwrap_or(0)
                ));
                let mut image = image::RgbaImage::from_pixel(420, 150, image::Rgba([255, 255, 255, 0]));
                let paint_strokes: Vec<PaintStroke> = strokes
                    .borrow()
                    .iter()
                    .map(|stroke| PaintStroke {
                        points: stroke
                            .iter()
                            .map(|(x, y)| (*x, *y))
                            .collect::<Vec<(f32, f32)>>(),
                        color: image::Rgba([15, 20, 26, 255]),
                        width: 4.0,
                    })
                    .collect();
                burn_strokes(&mut image, &paint_strokes);
                if save_image_copy(&image, &path).is_ok() {
                    result = Some(path);
                }
                break;
            }
            _ => break,
        }
    }
    dialog.close();
    result
}

impl AppState {
    fn canvas_zoom_at(&self, factor: f64) {
        if self.data.kind.get().is_image() {
            self.set_image_zoom(self.data.target_zoom.get() * factor);
        } else if self.data.kind.get().is_paged() {
            self.data.doc_zoom.set(
                (self.data.doc_zoom.get() * factor).clamp(0.05, 60.0),
            );
            self.render_engine_pages();
        }
    }

    fn canvas_handle_press(&self, x: f64, y: f64) {
        let kind = self.data.kind.get();
        if kind.is_image() {
            if self.data.pixbuf.borrow().is_none() {
                return;
            }
            let w = f64::from(self.canvas.allocated_width().max(1));
            let h = f64::from(self.canvas.allocated_height().max(1));
            let (cx, cy, cw, ch) = image_content_rect(&self.data, w, h);
            if self.data.crop_mode.get() && cw > 0.0 && ch > 0.0 {
                let nx = ((x - cx) / cw).clamp(0.0, 1.0) as f32;
                let ny = ((y - cy) / ch).clamp(0.0, 1.0) as f32;
                let (rx, ry, rw, rh) = self.data.crop_rect.get();
                if nx >= rx && nx <= rx + rw && ny >= ry && ny <= ry + rh && rw > 0.01 && rh > 0.01 {
                    self.data.crop_move.set(true);
                    self.data.crop_move_offset.set((nx - rx, ny - ry));
                } else {
                    self.data.crop_move.set(false);
                    self.data.crop_start.set(Some((nx, ny)));
                    self.data.crop_rect.set((nx, ny, 0.0, 0.0));
                }
                self.canvas.queue_draw();
                return;
            }
            if self.data.paint_mode.get() && cw > 0.0 && ch > 0.0 {
                let nx = ((x - cx) / cw).clamp(0.0, 1.0) as f32;
                let ny = ((y - cy) / ch).clamp(0.0, 1.0) as f32;
                *self.data.paint_current.borrow_mut() = vec![(nx, ny)];
                self.canvas.queue_draw();
                return;
            }
            self.data.dragging.set(true);
            self.data.drag_last.set((x, y));
            return;
        }
        if kind.is_paged() {
            let w = f64::from(self.canvas.allocated_width().max(1));
            let h = f64::from(self.canvas.allocated_height().max(1));
            let Some((page, px, py, _)) = page_point_from_screen(&self.data, w, h, x, y) else {
                return;
            };
            let tool = self.data.pdf_tool.get();
            if tool == PdfTool::Select {
                self.data.selection_page.set(page);
                self.data.selection_anchor.set(Some((page, px, py)));
                self.data.selecting.set(true);
                self.data.drag_start.set(None);
                self.data.drag_current.set(None);
                self.data.selected_boxes.borrow_mut().clear();
                *self.data.search_highlight.borrow_mut() = None;
                self.canvas.queue_draw();
            } else if tool == PdfTool::Ink {
                self.data.drag_start.set(Some((page, px, py)));
                self.data.drag_current.set(Some((page, px, py)));
                *self.data.ink_points.borrow_mut() = vec![(px, py)];
                self.canvas.queue_draw();
            } else {
                self.data.drag_start.set(Some((page, px, py)));
                self.data.drag_current.set(Some((page, px, py)));
                self.canvas.queue_draw();
            }
        }
    }

    fn canvas_handle_motion(&self, x: f64, y: f64) {
        let kind = self.data.kind.get();
        if kind.is_image() {
            let w = f64::from(self.canvas.allocated_width().max(1));
            let h = f64::from(self.canvas.allocated_height().max(1));
            if self.data.crop_mode.get() {
                let (cx, cy, cw, ch) = image_content_rect(&self.data, w, h);
                if cw <= 0.0 || ch <= 0.0 {
                    return;
                }
                let nx = ((x - cx) / cw).clamp(0.0, 1.0) as f32;
                let ny = ((y - cy) / ch).clamp(0.0, 1.0) as f32;
                if self.data.crop_move.get() {
                    let (ox, oy) = self.data.crop_move_offset.get();
                    let (_, _, rw, rh) = self.data.crop_rect.get();
                    let rx = (nx - ox).clamp(0.0, (1.0 - rw).max(0.0));
                    let ry = (ny - oy).clamp(0.0, (1.0 - rh).max(0.0));
                    self.data.crop_rect.set((rx, ry, rw, rh));
                } else if let Some((sx, sy)) = self.data.crop_start.get() {
                    let rx = sx.min(nx);
                    let ry = sy.min(ny);
                    let rw = (nx - sx).abs();
                    let rh = (ny - sy).abs();
                    self.data.crop_rect.set((rx, ry, rw, rh));
                }
                self.canvas.queue_draw();
                return;
            }
            if self.data.paint_mode.get() {
                let (cx, cy, cw, ch) = image_content_rect(&self.data, w, h);
                if cw <= 0.0 || ch <= 0.0 {
                    return;
                }
                let nx = ((x - cx) / cw).clamp(0.0, 1.0) as f32;
                let ny = ((y - cy) / ch).clamp(0.0, 1.0) as f32;
                let mut current = self.data.paint_current.borrow_mut();
                let add = current
                    .last()
                    .map(|(lx, ly)| ((nx - lx).powi(2) + (ny - ly).powi(2)).sqrt() > 0.001)
                    .unwrap_or(true);
                if add {
                    current.push((nx, ny));
                    drop(current);
                    self.canvas.queue_draw();
                }
                return;
            }
            if self.data.dragging.get() && self.data.pixbuf.borrow().is_some() {
                let (lx, ly) = self.data.drag_last.get();
                self.data.drag_last.set((x, y));
                self.data.pan_x.set(self.data.pan_x.get() + (x - lx));
                self.data.pan_y.set(self.data.pan_y.get() + (y - ly));
                self.clamp_image_pan(self.data.target_zoom.get());
                self.canvas.queue_draw();
            }
            return;
        }
        if kind.is_paged() {
            let w = f64::from(self.canvas.allocated_width().max(1));
            let h = f64::from(self.canvas.allocated_height().max(1));
            if self.data.pdf_tool.get() == PdfTool::Ink {
                if let Some((page, _, _)) = self.data.drag_start.get() {
                    if let Some((found_page, px, py, _)) = page_point_from_screen(&self.data, w, h, x, y) {
                        if found_page == page {
                            self.data.drag_current.set(Some((page, px, py)));
                            self.data.ink_points.borrow_mut().push((px, py));
                            self.canvas.queue_draw();
                        }
                    }
                }
                return;
            }
            if let Some((page, _, _)) = self.data.drag_start.get() {
                if let Some((found_page, px, py, _)) = page_point_from_screen(&self.data, w, h, x, y) {
                    if found_page == page {
                        self.data.drag_current.set(Some((page, px, py)));
                        self.canvas.queue_draw();
                    }
                }
            } else if self.data.selecting.get() {
                if let Some((page, _, _)) = self.data.selection_anchor.get() {
                    if let Some((found_page, px, py, _)) = page_point_from_screen(&self.data, w, h, x, y) {
                        if found_page == page {
                            self.data.drag_current.set(Some((page, px, py)));
                            self.canvas.queue_draw();
                        }
                    }
                }
            }
        }
    }

    fn canvas_handle_release(&self, x: f64, y: f64) {
        let kind = self.data.kind.get();
        if kind.is_image() {
            if self.data.crop_mode.get() {
                let (_, _, rw, rh) = self.data.crop_rect.get();
                if rw < 0.01 || rh < 0.01 {
                    self.data.crop_rect.set((0.1, 0.1, 0.8, 0.8));
                }
                self.data.crop_start.set(None);
                self.data.crop_move.set(false);
                self.refresh_tools_panel();
                self.canvas.queue_draw();
                return;
            }
            if self.data.paint_mode.get() {
                let points = std::mem::take(&mut *self.data.paint_current.borrow_mut());
                if points.len() >= 2 {
                    let color = self.data.paint_color.get();
                    self.data.paint_strokes.borrow_mut().push(PaintStroke {
                        points,
                        color: image::Rgba([color.0, color.1, color.2, color.3]),
                        width: self.data.paint_width.get(),
                    });
                    self.apply_image_edits();
                }
                self.canvas.queue_draw();
                return;
            }
            self.data.dragging.set(false);
            return;
        }
        if kind.is_paged() {
            let w = f64::from(self.canvas.allocated_width().max(1));
            let h = f64::from(self.canvas.allocated_height().max(1));
            if self.data.selecting.get() {
                self.data.selecting.set(false);
                let anchor = self.data.selection_anchor.get();
                let current = self.data.drag_current.get();
                self.data.selection_anchor.set(None);
                self.data.drag_current.set(None);
                if let (Some((page, x0, y0)), Some((page2, x1, y1))) = (anchor, current) {
                    if page == page2 {
                        let left = x0.min(x1);
                        let right = x0.max(x1);
                        let top = y0.min(y1);
                        let bottom = y0.max(y1);
                        if let Some(text) = self.ensure_page_text(page) {
                            let selected: Vec<TextBox> = text
                                .boxes
                                .into_iter()
                                .filter(|item| {
                                    let cx = item.x + item.w * 0.5;
                                    let cy = item.y + item.h * 0.5;
                                    cx >= left && cx <= right && cy >= top && cy <= bottom
                                })
                                .collect();
                            *self.data.selected_boxes.borrow_mut() = selected;
                            self.data.selection_page.set(page);
                        }
                    }
                }
                self.canvas.queue_draw();
                return;
            }
            let tool = self.data.pdf_tool.get();
            let start = self.data.drag_start.get();
            let current = self.data.drag_current.get();
            if tool == PdfTool::Ink {
                let page = start.map(|(page, _, _)| page);
                let points = std::mem::take(&mut *self.data.ink_points.borrow_mut());
                self.data.drag_start.set(None);
                self.data.drag_current.set(None);
                if let Some(page) = page {
                    if points.len() >= 2 {
                        let wire: Vec<Vec<f64>> = points.iter().map(|(px, py)| vec![*px, *py]).collect();
                        let color = rgba_color(self.data.annotation_color.get());
                        if self.pdf_direct_tool(
                            "annot.add",
                            json!({
                                "page": page + 1,
                                "author": "Finn Viewer",
                                "type": "ink",
                                "strokes": [wire],
                                "color": color,
                                "width": 2.0
                            }),
                        ) {}
                    }
                }
                self.canvas.queue_draw();
                return;
            }
            self.data.drag_start.set(None);
            self.data.drag_current.set(None);
            if let (Some((page, x0, y0)), Some((page2, x1, y1))) = (start, current) {
                if page == page2 {
                    let rx = x0.min(x1);
                    let ry = y0.min(y1);
                    let rw = (x1 - x0).abs();
                    let rh = (y1 - y0).abs();
                    self.perform_pdf_tool(tool, page, rx, ry, rw, rh, (x1, y1));
                }
            }
            let _ = (x, y, w, h);
            self.canvas.queue_draw();
        }
    }

    fn perform_pdf_tool(
        &self,
        tool: PdfTool,
        page: usize,
        rx: f64,
        ry: f64,
        rw: f64,
        rh: f64,
        end: (f64, f64),
    ) {
        if !self.settings_action_enabled() {
            return;
        }
        let color = rgba_color(self.data.annotation_color.get());
        let rect_array = json!([rx, ry, rx + rw, ry + rh]);
        let small = rw < 2.0 || rh < 2.0;
        match tool {
            PdfTool::Select | PdfTool::Ink => {}
            PdfTool::Note => {
                if small {
                    let Some(text) = ask_text(&self.window, "Note", "Note text:", "") else {
                        return;
                    };
                    if text.trim().is_empty() {
                        return;
                    }
                    self.pdf_direct_tool(
                        "annot.add",
                        json!({
                            "page": page + 1,
                            "author": "Finn Viewer",
                            "type": "note",
                            "at": [rx, ry],
                            "contents": text
                        }),
                    );
                }
            }
            PdfTool::Redact => {
                if !small {
                    self.data.redact_marks.borrow_mut().push((page, (rx, ry, rw, rh)));
                    self.refresh_tools_panel();
                    self.canvas.queue_draw();
                }
            }
            PdfTool::Highlight | PdfTool::Underline | PdfTool::Strikeout => {
                if small {
                    return;
                }
                let kind = match tool {
                    PdfTool::Highlight => "highlight",
                    PdfTool::Underline => "underline",
                    _ => "strikeout",
                };
                let quad = json!([rx, ry, rx + rw, ry, rx + rw, ry + rh, rx, ry + rh]);
                self.pdf_direct_tool(
                    "annot.add",
                    json!({
                        "page": page + 1,
                        "author": "Finn Viewer",
                        "type": kind,
                        "quads": [quad],
                        "color": color
                    }),
                );
            }
            PdfTool::Rect | PdfTool::Oval => {
                if small {
                    return;
                }
                let kind = if tool == PdfTool::Oval { "oval" } else { "rectangle" };
                self.pdf_direct_tool(
                    "annot.add",
                    json!({
                        "page": page + 1,
                        "author": "Finn Viewer",
                        "type": kind,
                        "rect": rect_array,
                        "color": color,
                        "width": 2.0,
                        "fill": color,
                        "fill_opacity": 0.3
                    }),
                );
            }
            PdfTool::Line | PdfTool::Arrow => {
                if small {
                    return;
                }
                let kind = if tool == PdfTool::Arrow { "arrow" } else { "line" };
                self.pdf_direct_tool(
                    "annot.add",
                    json!({
                        "page": page + 1,
                        "author": "Finn Viewer",
                        "type": kind,
                        "from": [rx, ry],
                        "to": [end.0, end.1],
                        "color": color,
                        "width": 2.0
                    }),
                );
            }
            PdfTool::TextBox => {
                let Some(text) = ask_text(&self.window, "Text box", "Text:", "") else {
                    return;
                };
                if text.trim().is_empty() {
                    return;
                }
                let width = if small { 180.0 } else { rw };
                let height = if small { 36.0 } else { rh };
                self.pdf_direct_tool(
                    "annot.add",
                    json!({
                        "page": page + 1,
                        "author": "Finn Viewer",
                        "type": "textbox",
                        "rect": [rx, ry, rx + width, ry + height],
                        "contents": text,
                        "color": "#1B1E22"
                    }),
                );
            }
            PdfTool::Signature => {
                let Some(path) = signature_pad_dialog(&self.window) else {
                    return;
                };
                let width = if small { 160.0 } else { rw };
                let height = if small { 60.0 } else { rh };
                let result = self.pdf_direct_tool(
                    "annot.stamp_image",
                    json!({
                        "page": page + 1,
                        "author": "Finn Viewer",
                        "path": path.to_string_lossy(),
                        "rect": [rx, ry, rx + width, ry + height],
                        "name": "Signature"
                    }),
                );
                let _ = fs::remove_file(&path);
                let _ = result;
            }
        }
    }

    fn open_search(&self) {
        self.data.search_open.set(!self.data.search_open.get());
        let open = self.data.search_open.get();
        self.search_bar.set_visible(open);
        if open {
            reveal(&self.search_bar);
            self.search_entry.grab_focus();
        }
    }

    fn close_search(&self) {
        self.data.search_open.set(false);
        self.search_bar.set_visible(false);
        *self.data.search_highlight.borrow_mut() = None;
        self.data.search_hits.borrow_mut().clear();
        self.data.search_index.set(-1);
        self.canvas.queue_draw();
    }

    fn run_search(&self) {
        let query = self.search_entry.text().trim().to_string();
        *self.data.search_query.borrow_mut() = query.clone();
        self.data.search_hits.borrow_mut().clear();
        self.data.search_index.set(-1);
        *self.data.search_highlight.borrow_mut() = None;
        if query.is_empty() {
            self.search_status.set_text("");
            self.canvas.queue_draw();
            return;
        }
        let kind = self.data.kind.get();
        if kind.is_paged() {
            let count = self.data.pages.borrow().len();
            let lower = query.to_lowercase();
            let mut hits = Vec::new();
            for page in 0..count.min(400) {
                let Some(text) = self.ensure_page_text(page) else {
                    continue;
                };
                let mut found_boxes = false;
                for item in &text.boxes {
                    if item.text.to_lowercase().contains(&lower) {
                        found_boxes = true;
                        hits.push(SearchHit {
                            page,
                            rect: Some((item.x, item.y, item.w, item.h)),
                        });
                        if hits.len() >= 2000 {
                            break;
                        }
                    }
                }
                if !found_boxes && text.text.to_lowercase().contains(&lower) {
                    hits.push(SearchHit {
                        page,
                        rect: None,
                    });
                }
                if hits.len() >= 2000 {
                    break;
                }
            }
            *self.data.search_hits.borrow_mut() = hits;
        } else {
            let buffer = self.text_view.buffer().expect("text view buffer");
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).unwrap_or_default();
            let lower = text.to_lowercase();
            let needle = query.to_lowercase();
            let mut hits = Vec::new();
            let mut offset = 0usize;
            let mut char_offset = 0usize;
            while let Some(pos) = lower[offset..].find(&needle) {
                let start = offset + pos;
                char_offset += lower[offset..start].chars().count();
                hits.push(SearchHit {
                    page: char_offset,
                    rect: None,
                });
                char_offset += needle.chars().count();
                offset = start + needle.len().max(1);
                if hits.len() >= 2000 {
                    break;
                }
            }
            *self.data.search_hits.borrow_mut() = hits;
        }
        let count = self.data.search_hits.borrow().len();
        if count > 0 {
            self.data.search_index.set(0);
            self.search_status.set_text(&format!("1 of {count}"));
            self.apply_search_step();
        } else {
            self.search_status.set_text("No matches");
        }
    }

    fn step_search(&self, delta: isize) {
        let count = self.data.search_hits.borrow().len() as isize;
        if count <= 0 {
            return;
        }
        let current = self.data.search_index.get();
        let next = (current + delta).rem_euclid(count);
        self.data.search_index.set(next);
        self.search_status
            .set_text(&format!("{} of {count}", next + 1));
        self.apply_search_step();
    }

    fn apply_search_step(&self) {
        let index = self.data.search_index.get();
        if index < 0 {
            return;
        }
        let Some(hit) = self.data.search_hits.borrow().get(index as usize).cloned() else {
            return;
        };
        let kind = self.data.kind.get();
        if kind.is_paged() {
            self.go_to_page(hit.page);
            *self.data.search_highlight.borrow_mut() = Some(hit);
            self.canvas.queue_draw();
        } else {
            let buffer = self.text_view.buffer().expect("text view buffer");
            let needle_len = self.data.search_query.borrow().chars().count() as i32;
            let start = hit.page as i32;
            let mut start_iter = buffer.iter_at_offset(start);
            let mut end_iter = buffer.iter_at_offset(start + needle_len);
            buffer.select_range(&start_iter, &end_iter);
            self.text_view
                .scroll_to_iter(&mut start_iter, 0.15, false, 0.0, 0.0);
            let _ = &mut end_iter;
        }
    }
}

impl AppState {
    fn print_current(&self) {
        let kind = self.data.kind.get();
        let pixbuf: Option<gtk::gdk_pixbuf::Pixbuf> = if kind.is_image() {
            let rendered = self
                .data
                .rendered
                .borrow()
                .clone()
                .or_else(|| self.data.pixbuf.borrow().clone());
            rendered.and_then(|pb| {
                let mut rgba = image_edit::pixbuf_to_rgba(&pb)?;
                if self.data.crop_mode.get() {
                    rgba = image_edit::crop_normalized(&rgba, self.data.crop_rect.get());
                }
                let view = image_edit::transform_view(
                    &rgba,
                    self.data.rotation.get(),
                    self.data.flip_h.get(),
                    self.data.flip_v.get(),
                );
                image_edit::rgba_to_pixbuf(&view)
            })
        } else if kind.is_paged() {
            self.data
                .page_images
                .borrow()
                .iter()
                .find(|(page, _)| *page == self.data.current_page.get())
                .map(|(_, pixbuf)| pixbuf.clone())
        } else {
            None
        };
        let Some(pixbuf) = pixbuf else {
            show_message(&self.window, "Print", "There is no page or image to print.", MessageType::Info);
            return;
        };
        let operation = gtk::PrintOperation::new();
        let name = self
            .data
            .path
            .borrow()
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("Viewer")
            .to_string();
        operation.set_job_name(&format!("{name} - Viewer"));
        operation.set_n_pages(1);
        operation.connect_draw_page(move |operation, context, _page| {
            let Some(cr) = context.cairo_context() else {
                return;
            };
            let page_w = context.width();
            let page_h = context.height();
            let _ = operation;
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.paint();
            let iw = f64::from(pixbuf.width()).max(1.0);
            let ih = f64::from(pixbuf.height()).max(1.0);
            let margin = (page_w.min(page_h) * 0.03).max(8.0);
            let scale = ((page_w - margin * 2.0) / iw)
                .min((page_h - margin * 2.0) / ih)
                .max(0.01);
            let draw_w = iw * scale;
            let draw_h = ih * scale;
            cr.translate((page_w - draw_w) * 0.5, (page_h - draw_h) * 0.5);
            cr.scale(scale, scale);
            cr.set_source_pixbuf(&pixbuf, 0.0, 0.0);
            let _ = cr.paint();
        });
        if let Err(error) = operation.run(
            gtk::PrintOperationAction::PrintDialog,
            Some(&self.window),
        ) {
            show_message(&self.window, "Print failed", &error.to_string(), MessageType::Error);
        }
    }

    fn open_dialog(&self) {
        let extensions = [
            "pdf", "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "svg", "svgz",
            "docx", "docm", "doc", "odt", "rtf", "xlsx", "xlsm", "ods", "pptx", "ppt", "pot",
            "pps", "txt", "log", "md", "markdown", "html", "htm", "csv", "tsv", "epub", "mp4",
            "mkv", "webm", "mov", "avi", "m4v", "ogv",
        ];
        let paths = choose_open_files(
            &self.window,
            "Open document",
            "Documents and images",
            &extensions,
            false,
        );
        if let Some(path) = paths.first() {
            self.load_path(path.clone());
        }
    }

    fn toggle_two_page(&self) {
        if !self.data.kind.get().is_paged() {
            return;
        }
        let enable = !self.data.two_page.get();
        self.data.two_page.set(enable);
        if enable {
            let current = self.data.current_page.get();
            if current % 2 == 1 {
                self.data.current_page.set(current - 1);
            }
        }
        self.data.doc_zoom.set(1.0);
        self.render_engine_pages();
        self.update_nav_controls();
    }
}

fn install_css(window: &gtk::Window) {
    let build = |pref: &preferences::Preferences| -> String {
        let accent = pref.accent.as_deref().unwrap_or("#0066DB");
        if pref.dark {
            format!(
                r#"
.viewer-topbar {{
    background: rgba(20, 24, 34, 0.72);
    border-bottom: 1px solid rgba(255, 255, 255, 0.09);
    padding: 5px 12px;
}}
.viewer-title {{ font-size: 14px; font-weight: 600; color: #F5F7FA; }}
.viewer-dims {{ font-size: 12px; color: #9BA4B5; }}
.viewer-btn {{
    background: transparent;
    color: #F5F7FA;
    border: none;
    border-radius: 100px;
    min-height: 28px;
    min-width: 28px;
    padding: 0 9px;
    font-size: 13px;
    font-weight: 500;
    box-shadow: none;
}}
.viewer-btn:hover {{ background: rgba(255, 255, 255, 0.12); }}
.viewer-btn:disabled {{ opacity: 0.4; }}
.viewer-btn.accent {{ background: {accent}; color: #FFFFFF; }}
.viewer-pill {{
    background: rgba(20, 24, 34, 0.82);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 100px;
    padding: 4px 10px;
}}
.viewer-searchbar {{
    background: rgba(20, 24, 34, 0.88);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 100px;
    padding: 4px 8px;
}}
.viewer-notice {{
    background: rgba(23, 27, 36, 0.90);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 14px;
    padding: 20px 24px;
}}
.viewer-notice-title {{ font-size: 17px; font-weight: 600; color: #F5F7FA; }}
.viewer-notice-body {{ font-size: 13px; color: #A6B0C0; }}
.viewer-info {{
    background: rgba(20, 24, 34, 0.90);
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 12px;
    padding: 12px 14px;
}}
.viewer-info label {{ font-size: 12px; color: #E2E8F0; }}
.viewer-tools {{
    background: rgba(20, 24, 34, 0.78);
    border-left: 1px solid rgba(255, 255, 255, 0.10);
    padding: 10px 12px;
}}
.viewer-tools label {{ color: #E2E8F0; }}
.viewer-section-title {{ font-size: 11px; font-weight: 700; color: #9BA4B5; margin-top: 4px; }}
.viewer-panel-hint {{ font-size: 11px; color: #8E98A8; }}
.viewer-thumb {{
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 5px;
    margin: 2px;
}}
.viewer-thumb:hover {{ background: rgba(255, 255, 255, 0.08); }}
.viewer-thumb.active {{ background: rgba(255, 255, 255, 0.12); border-color: {accent}; }}
.viewer-thumb-label {{ font-size: 11px; color: #CBD5E1; }}
.viewer-text-view {{
    background: rgba(20, 24, 34, 0.72);
    color: #E6EDF5;
    font-size: 14px;
}}
.viewer-text-view text {{ background: rgba(20, 24, 34, 0.72); color: #E6EDF5; }}
.viewer-text-view selection {{ background: rgba(70, 130, 220, 0.55); color: #FFFFFF; }}
.viewer-tree-view {{
    background: rgba(20, 24, 34, 0.80);
    color: #E6EDF5;
}}
.viewer-tree-view:selected {{ background: rgba(70, 130, 220, 0.45); color: #FFFFFF; }}
.viewer-page-entry {{
    min-height: 22px;
    min-width: 30px;
    padding: 0 4px;
    border-radius: 8px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    background: rgba(255, 255, 255, 0.08);
    color: #F5F7FA;
}}
"#
            )
        } else {
            format!(
                r#"
.viewer-topbar {{
    background: rgba(255, 255, 255, 0.72);
    border-bottom: 1px solid rgba(0, 0, 0, 0.07);
    padding: 5px 12px;
}}
.viewer-title {{ font-size: 14px; font-weight: 600; color: #0F141A; }}
.viewer-dims {{ font-size: 12px; color: #5B6472; }}
.viewer-btn {{
    background: transparent;
    color: #0F141A;
    border: none;
    border-radius: 100px;
    min-height: 28px;
    min-width: 28px;
    padding: 0 9px;
    font-size: 13px;
    font-weight: 500;
    box-shadow: none;
}}
.viewer-btn:hover {{ background: rgba(0, 0, 0, 0.07); }}
.viewer-btn:disabled {{ opacity: 0.38; }}
.viewer-btn.accent {{ background: {accent}; color: #FFFFFF; }}
.viewer-pill {{
    background: rgba(255, 255, 255, 0.86);
    border: 1px solid rgba(0, 0, 0, 0.08);
    border-radius: 100px;
    padding: 4px 10px;
}}
.viewer-searchbar {{
    background: rgba(255, 255, 255, 0.92);
    border: 1px solid rgba(0, 0, 0, 0.10);
    border-radius: 100px;
    padding: 4px 8px;
}}
.viewer-notice {{
    background: rgba(255, 255, 255, 0.92);
    border: 1px solid rgba(0, 0, 0, 0.08);
    border-radius: 14px;
    padding: 20px 24px;
}}
.viewer-notice-title {{ font-size: 17px; font-weight: 600; color: #0F141A; }}
.viewer-notice-body {{ font-size: 13px; color: #4B5563; }}
.viewer-info {{
    background: rgba(255, 255, 255, 0.92);
    border: 1px solid rgba(0, 0, 0, 0.08);
    border-radius: 12px;
    padding: 12px 14px;
}}
.viewer-info label {{ font-size: 12px; color: #1F2937; }}
.viewer-tools {{
    background: rgba(255, 255, 255, 0.76);
    border-left: 1px solid rgba(0, 0, 0, 0.08);
    padding: 10px 12px;
}}
.viewer-tools label {{ color: #1F2937; }}
.viewer-section-title {{ font-size: 11px; font-weight: 700; color: #5B6472; margin-top: 4px; }}
.viewer-panel-hint {{ font-size: 11px; color: #6B7280; }}
.viewer-thumb {{
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 5px;
    margin: 2px;
}}
.viewer-thumb:hover {{ background: rgba(0, 0, 0, 0.06); }}
.viewer-thumb.active {{ background: rgba(0, 0, 0, 0.08); border-color: {accent}; }}
.viewer-thumb-label {{ font-size: 11px; color: #374151; }}
.viewer-text-view {{
    background: rgba(255, 255, 255, 0.88);
    color: #14181F;
    font-size: 14px;
}}
.viewer-text-view text {{ background: rgba(255, 255, 255, 0.88); color: #14181F; }}
.viewer-text-view selection {{ background: rgba(0, 102, 219, 0.25); color: #14181F; }}
.viewer-tree-view {{
    background: rgba(255, 255, 255, 0.90);
    color: #14181F;
}}
.viewer-tree-view:selected {{ background: rgba(0, 102, 219, 0.20); color: #14181F; }}
.viewer-page-entry {{
    min-height: 22px;
    min-width: 30px;
    padding: 0 4px;
    border-radius: 8px;
    border: 1px solid rgba(0, 0, 0, 0.14);
    background: rgba(255, 255, 255, 0.85);
    color: #0F141A;
}}
"#
            )
        }
    };
    let provider = gtk::CssProvider::new();
    let _ = provider.load_from_data(build(&preferences::current()).as_bytes());
    if let Some(screen) = gtk::gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
    }
    preferences::subscribe_widget(window, move |_, pref| {
        let _ = provider.load_from_data(build(pref).as_bytes());
    });
}

pub fn build_ui(initial: Option<PathBuf>) -> GlassWindow {
    let glass = GlassWindow::new("Viewer", 1120, 740, 12.0);
    glass.set_tint_alpha(0.72);
    let win = glass.window().clone();
    win.set_size_request(780, 520);
    install_css(&win);

    let root = Box::new(Orientation::Vertical, 0);

    // Floating frosted top bar
    let top_eb = gtk::EventBox::new();
    top_eb.set_visible_window(false);
    let topbar = Box::new(Orientation::Horizontal, 6);
    style(&topbar, "viewer-topbar");
    top_eb.add(&topbar);
    GlassWindow::attach_drag_handle(&win, &top_eb);

    let title_col = Box::new(Orientation::Vertical, 0);
    title_col.set_size_request(170, -1);
    let filename_lbl = Label::new(Some("Viewer"));
    filename_lbl.set_xalign(0.0);
    filename_lbl.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    filename_lbl.set_max_width_chars(24);
    style(&filename_lbl, "viewer-title");
    let dims_lbl = Label::new(Some("Open a document or image"));
    dims_lbl.set_xalign(0.0);
    dims_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    dims_lbl.set_max_width_chars(34);
    style(&dims_lbl, "viewer-dims");
    title_col.pack_start(&filename_lbl, false, false, 0);
    title_col.pack_start(&dims_lbl, false, false, 0);
    topbar.pack_start(&title_col, true, true, 4);

    let mk_top_btn = |label: &str, tip: &str, accent: bool| {
        let button = Button::with_label(label);
        button.set_focus_on_click(false);
        button.set_tooltip_text(Some(tip));
        style(&button, "viewer-btn");
        if accent {
            style(&button, "accent");
        }
        button
    };
    let sidebar_btn = mk_top_btn("Sidebar", "Show or hide the page/gallery rail", false);
    let open_btn = mk_top_btn("Open", "Open a document or image (Ctrl+O)", true);
    let save_btn = mk_top_btn("Save copy", "Save a new copy; the source file is never changed", false);
    let print_btn = mk_top_btn("Print", "Print the current page or image", false);
    let edit_btn = mk_top_btn("Edit", "Show image editing tools", false);
    let tools_btn = mk_top_btn("Tools", "Show PDF editing tools", false);
    let find_btn = mk_top_btn("Find", "Search in this document (Ctrl+F)", false);
    let slideshow_btn = mk_top_btn("Slideshow", "Start a slideshow of the folder images", false);
    for button in [
        &sidebar_btn,
        &open_btn,
        &save_btn,
        &print_btn,
        &edit_btn,
        &tools_btn,
        &find_btn,
        &slideshow_btn,
    ] {
        topbar.pack_start(button, false, false, 0);
    }
    let controls = WindowControlsPill::new(&win);
    topbar.pack_start(controls.widget(), false, false, 0);
    root.pack_start(&top_eb, false, false, 0);

    let content = Box::new(Orientation::Horizontal, 0);
    content.set_vexpand(true);

    // Left page/gallery rail
    let sidebar = GlassSidebar::new(SIDEBAR_WIDTH);
    let sidebar_list = Box::new(Orientation::Vertical, 2);
    sidebar_list.set_margin_top(6);
    sidebar_list.set_margin_bottom(6);
    sidebar_list.set_margin_start(4);
    sidebar_list.set_margin_end(4);
    let sidebar_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    sidebar_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    sidebar_scroll.set_vexpand(true);
    sidebar_scroll.add(&sidebar_list);
    sidebar.widget().pack_start(&sidebar_scroll, true, true, 0);
    let sidebar_root = sidebar.widget().clone();
    hide_initially(&sidebar_root);
    content.pack_start(&sidebar_root, false, false, 0);

    // Main stage
    let overlay = Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);
    let canvas = DrawingArea::new();
    canvas.set_hexpand(true);
    canvas.set_vexpand(true);
    canvas.add_events(
        gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::BUTTON1_MOTION_MASK,
    );
    overlay.add(&canvas);

    let text_view = TextView::new();
    text_view.set_editable(false);
    text_view.set_cursor_visible(false);
    text_view.set_wrap_mode(gtk::WrapMode::WordChar);
    text_view.set_left_margin(34);
    text_view.set_right_margin(34);
    text_view.set_top_margin(26);
    text_view.set_bottom_margin(26);
    text_view.style_context().add_class("viewer-text-view");
    let text_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    text_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    text_scroll.add(&text_view);
    hide_initially(&text_scroll);
    overlay.add_overlay(&text_scroll);

    let csv_tree = TreeView::new();
    csv_tree.style_context().add_class("viewer-tree-view");
    let csv_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    csv_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    csv_scroll.add(&csv_tree);
    hide_initially(&csv_scroll);
    overlay.add_overlay(&csv_scroll);

    // Search bar overlay
    let search_bar = Box::new(Orientation::Horizontal, 6);
    search_bar.set_halign(Align::Center);
    search_bar.set_valign(Align::Start);
    search_bar.set_margin_top(10);
    search_bar.style_context().add_class("viewer-searchbar");
    let search_entry = Entry::new();
    search_entry.set_placeholder_text(Some("Find in document"));
    search_entry.set_width_chars(28);
    let search_status = Label::new(Some(""));
    let search_prev = tool_button("‹", "Previous match");
    let search_next = tool_button("›", "Next match");
    let search_close = tool_button("×", "Close search");
    search_bar.pack_start(&search_entry, false, false, 0);
    search_bar.pack_start(&search_status, false, false, 0);
    search_bar.pack_start(&search_prev, false, false, 0);
    search_bar.pack_start(&search_next, false, false, 0);
    search_bar.pack_start(&search_close, false, false, 0);
    hide_initially(&search_bar);
    overlay.add_overlay(&search_bar);

    // Info card
    let info_card = Box::new(Orientation::Vertical, 6);
    info_card.set_halign(Align::End);
    info_card.set_valign(Align::Start);
    info_card.set_margin_top(12);
    info_card.set_margin_end(14);
    style(&info_card, "viewer-info");
    let info_text = Label::new(Some("No document loaded."));
    info_text.set_xalign(0.0);
    info_text.set_selectable(true);
    info_text.set_line_wrap(true);
    info_text.set_max_width_chars(46);
    info_text.show();
    info_card.pack_start(&info_text, false, false, 0);
    let info_actions = Box::new(Orientation::Horizontal, 4);
    info_actions.set_halign(Align::Start);
    let info_rot_l = tool_button("↺", "Rotate left (Shift+R)");
    let info_rot_r = tool_button("↻", "Rotate right (R)");
    let info_flip_h = tool_button("⇄", "Flip horizontal (H)");
    let info_flip_v = tool_button("⇅", "Flip vertical (V)");
    for button in [&info_rot_l, &info_rot_r, &info_flip_h, &info_flip_v] {
        info_actions.pack_start(button, false, false, 0);
    }
    info_actions.show_all();
    info_card.pack_start(&info_actions, false, false, 4);
    let info_actions2 = Box::new(Orientation::Horizontal, 4);
    info_actions2.set_halign(Align::Start);
    let info_reset = tool_button("Reset view", "Reset zoom, rotation and flips (Ctrl+0)");
    let info_copy = tool_button("Copy image", "Copy the image to the clipboard");
    for button in [&info_reset, &info_copy] {
        info_actions2.pack_start(button, false, false, 0);
    }
    info_actions2.show_all();
    info_card.pack_start(&info_actions2, false, false, 0);
    info_card.set_no_show_all(true);
    info_card.show_all();
    info_card.set_visible(false);
    overlay.add_overlay(&info_card);

    // Notice card
    let notice_box = Box::new(Orientation::Vertical, 10);
    notice_box.set_halign(Align::Center);
    notice_box.set_valign(Align::Center);
    notice_box.set_size_request(400, -1);
    style(&notice_box, "viewer-notice");
    let notice_title = Label::new(Some("No document open"));
    style(&notice_title, "viewer-notice-title");
    let notice_body = Label::new(Some(
        "Open an image, PDF, Office document, text, CSV or EPUB.\nImages are decoded in Rust; documents render through finn-doc-engine and CraftLibs.",
    ));
    notice_body.set_line_wrap(true);
    notice_body.set_justify(gtk::Justification::Center);
    style(&notice_body, "viewer-notice-body");
    let notice_open = Button::with_label("Choose a file…");
    notice_open.set_halign(Align::Center);
    notice_open.set_focus_on_click(false);
    style(&notice_open, "viewer-btn");
    style(&notice_open, "accent");
    notice_box.pack_start(&notice_title, false, false, 0);
    notice_box.pack_start(&notice_body, false, false, 0);
    notice_box.pack_start(&notice_open, false, false, 4);
    notice_box.set_no_show_all(true);
    notice_box.show_all();
    notice_box.set_visible(false);
    overlay.add_overlay(&notice_box);

    // Bottom HUD pill
    let hud = Box::new(Orientation::Horizontal, 2);
    hud.set_halign(Align::Center);
    hud.set_valign(Align::End);
    hud.set_margin_bottom(16);
    style(&hud, "viewer-pill");
    let prev_btn = tool_button("◀", "Previous image, page or chapter (Left)");
    let next_btn = tool_button("▶", "Next image, page or chapter (Right)");
    let zoom_out_btn = tool_button("−", "Zoom out (-)");
    let zoom_lbl = tool_button("100%", "Actual size (0)");
    let zoom_in_btn = tool_button("+", "Zoom in (+)");
    let fit_btn = tool_button("Fit", "Fit to window or page (F)");
    let rot_l_btn = tool_button("↺", "Rotate image left (Shift+R)");
    let rot_r_btn = tool_button("↻", "Rotate image right (R)");
    let two_page_btn = tool_button("2P", "Toggle two-page book view");
    let page_entry = Entry::new();
    page_entry.set_width_chars(3);
    page_entry.set_max_width_chars(4);
    page_entry.set_has_frame(true);
    page_entry.set_alignment(0.5);
    page_entry.style_context().add_class("viewer-page-entry");
    page_entry.set_tooltip_text(Some("Jump to page"));
    let page_total = Label::new(Some("/ 0"));
    let info_btn = tool_button("Info", "Toggle document information (I)");
    for button in [
        &prev_btn,
        &next_btn,
        &zoom_out_btn,
        &zoom_lbl,
        &zoom_in_btn,
        &fit_btn,
        &rot_l_btn,
        &rot_r_btn,
        &two_page_btn,
    ] {
        hud.pack_start(button, false, false, 0);
    }
    hud.pack_start(&page_entry, false, false, 2);
    hud.pack_start(&page_total, false, false, 2);
    hud.pack_start(&info_btn, false, false, 0);
    overlay.add_overlay(&hud);
    content.pack_start(&overlay, true, true, 0);

    // Right tools panel
    let tools_scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    tools_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    tools_scroll.set_width_request(TOOLS_WIDTH);
    let tools_box = Box::new(Orientation::Vertical, 5);
    tools_box.style_context().add_class("viewer-tools");
    tools_box.set_margin_start(2);
    tools_box.set_margin_end(2);
    tools_scroll.add(&tools_box);
    hide_initially(&tools_scroll);
    content.pack_start(&tools_scroll, false, false, 0);
    root.pack_start(&content, true, true, 0);
    glass.set_child(&root);

    let data = Rc::new(ViewerData::default());
    let engine = Rc::new(RefCell::new(EngineClient::new()));
    let data_anim = data.clone();
    let weak_canvas = canvas.downgrade();
    let zoom_spring = SpringController::new(&canvas, Spring::control(1.0), move |value| {
        data_anim.visual_zoom.set(value);
        if let Some(area) = weak_canvas.upgrade() {
            area.queue_draw();
        }
    })
    .with_epsilon(0.0005);

    let state = AppState {
        window: win.clone(),
        canvas: canvas.clone(),
        data: data.clone(),
        engine,
        zoom_spring,
        filename_lbl,
        dims_lbl,
        zoom_lbl: zoom_lbl.clone(),
        page_entry: page_entry.clone(),
        page_total,
        notice_box,
        notice_title,
        notice_body,
        notice_open,
        info_card,
        info_text,
        info_actions,
        info_actions2,
        info_rot_l: info_rot_l.clone(),
        info_rot_r: info_rot_r.clone(),
        info_flip_h: info_flip_h.clone(),
        info_flip_v: info_flip_v.clone(),
        info_reset: info_reset.clone(),
        info_copy: info_copy.clone(),
        prev_btn,
        next_btn,
        fit_btn,
        rot_l_btn,
        rot_r_btn,
        two_page_btn,
        info_btn,
        zoom_out_btn,
        zoom_in_btn,
        hud,
        slideshow_btn,
        open_btn,
        save_btn,
        print_btn,
        tools_btn,
        sidebar_btn,
        edit_btn,
        find_btn,
        sidebar_root,
        sidebar_list,
        tools_scroll,
        tools_box,
        text_scroll,
        text_view,
        csv_scroll,
        csv_tree,
        search_bar,
        search_entry,
        search_status,
        search_prev: search_prev.clone(),
        search_next: search_next.clone(),
        search_close: search_close.clone(),
    };
    state.update_nav_controls();

    // Canvas draw and pointer events
    let data_draw = data.clone();
    canvas.connect_draw(move |area, cr| {
        let w = f64::from(area.allocated_width());
        let h = f64::from(area.allocated_height());
        draw_canvas(cr, w, h, &data_draw);
        glib::Propagation::Proceed
    });

    let st = state.clone();
    canvas.connect_scroll_event(move |_, event| {
        let factor: f64 = match event.direction() {
            gdk::ScrollDirection::Up => 1.15,
            gdk::ScrollDirection::Down => 1.0 / 1.15,
            gdk::ScrollDirection::Smooth => {
                let (_, dy) = event.delta();
                if dy < 0.0 {
                    1.12
                } else if dy > 0.0 {
                    1.0 / 1.12
                } else {
                    1.0
                }
            }
            _ => 1.0,
        };
        if (factor - 1.0).abs() > 1e-4 {
            st.canvas_zoom_at(factor);
        }
        glib::Propagation::Stop
    });

    let st = state.clone();
    canvas.connect_button_press_event(move |_, event| {
        if event.button() != 1 {
            return glib::Propagation::Proceed;
        }
        let (x, y) = event.position();
        if event.event_type() == gdk::EventType::DoubleButtonPress {
            if st.data.kind.get().is_image() && st.data.pixbuf.borrow().is_some() {
                if st.data.auto_fit.get() {
                    st.actual_size();
                } else {
                    st.fit_current();
                }
                return glib::Propagation::Stop;
            }
        }
        st.canvas_handle_press(x, y);
        glib::Propagation::Stop
    });

    let st = state.clone();
    canvas.connect_motion_notify_event(move |_, event| {
        let (x, y) = event.position();
        st.canvas_handle_motion(x, y);
        glib::Propagation::Proceed
    });

    let st = state.clone();
    canvas.connect_button_release_event(move |_, event| {
        if event.button() == 1 {
            let (x, y) = event.position();
            st.canvas_handle_release(x, y);
        }
        glib::Propagation::Proceed
    });

    let st = state.clone();
    canvas.connect_size_allocate(move |_, _| {
        st.schedule_layout_refresh();
    });

    // Top bar actions
    let st = state.clone();
    state.open_btn.connect_clicked(move |_| st.open_dialog());
    let st = state.clone();
    state.notice_open.connect_clicked(move |_| st.open_dialog());
    let st = state.clone();
    state.save_btn.connect_clicked(move |_| {
        if st.data.kind.get().is_image() {
            st.save_image_copy();
        } else if st.data.kind.get().is_pdf() {
            st.save_pdf_copy();
        }
    });
    let st = state.clone();
    state.print_btn.connect_clicked(move |_| st.print_current());
    let st = state.clone();
    state.sidebar_btn.connect_clicked(move |_| st.toggle_sidebar());
    let st = state.clone();
    state.tools_btn.connect_clicked(move |_| st.toggle_tools());
    let st = state.clone();
    state.edit_btn.connect_clicked(move |_| {
        if !st.data.tools_visible.get() {
            st.data.tools_visible.set(true);
            reveal(&st.tools_scroll);
            st.tools_btn.set_label("Hide tools");
        }
        st.refresh_tools_panel();
    });
    let st = state.clone();
    state.find_btn.connect_clicked(move |_| st.open_search());
    let st = state.clone();
    state.slideshow_btn.connect_clicked(move |_| st.toggle_slideshow());

    // HUD actions
    let st = state.clone();
    state.prev_btn.connect_clicked(move |_| st.step_gallery(-1));
    let st = state.clone();
    state.next_btn.connect_clicked(move |_| st.step_gallery(1));
    let st = state.clone();
    state.zoom_out_btn.connect_clicked(move |_| st.zoom_out());
    let st = state.clone();
    state.zoom_in_btn.connect_clicked(move |_| st.zoom_in());
    let st = state.clone();
    state.zoom_lbl.connect_clicked(move |_| st.actual_size());
    let st = state.clone();
    state.fit_btn.connect_clicked(move |_| st.fit_current());
    let st = state.clone();
    state.rot_l_btn.connect_clicked(move |_| st.rotate(-1));
    let st = state.clone();
    state.rot_r_btn.connect_clicked(move |_| st.rotate(1));
    let st = state.clone();
    state.two_page_btn.connect_clicked(move |_| st.toggle_two_page());
    let st = state.clone();
    state.page_entry.connect_activate(move |entry| {
        if let Ok(value) = entry.text().trim().parse::<usize>() {
            if value > 0 {
                st.go_to_page(value - 1);
            }
        }
        st.update_nav_controls();
    });
    let st = state.clone();
    state.info_btn.connect_clicked(move |_| {
        st.update_info_card();
        let show = !st.info_card.is_visible();
        if show {
            reveal(&st.info_card);
            st.update_info_card();
        } else {
            st.info_card.set_visible(false);
        }
    });

    // Info card quick actions
    let st = state.clone();
    state.info_rot_l.connect_clicked(move |_| st.rotate(-1));
    let st = state.clone();
    state.info_rot_r.connect_clicked(move |_| st.rotate(1));
    let st = state.clone();
    state.info_flip_h.connect_clicked(move |_| st.toggle_flip(true));
    let st = state.clone();
    state.info_flip_v.connect_clicked(move |_| st.toggle_flip(false));
    let st = state.clone();
    state.info_reset.connect_clicked(move |_| st.reset_view());
    let st = state.clone();
    state.info_copy.connect_clicked(move |_| st.copy_image());

    // Search bar actions
    let st = state.clone();
    state.search_entry.connect_activate(move |_| st.run_search());
    let st = state.clone();
    state.search_close.connect_clicked(move |_| st.close_search());
    let st = state.clone();
    state.search_prev.connect_clicked(move |_| st.step_search(-1));
    let st = state.clone();
    state.search_next.connect_clicked(move |_| st.step_search(1));

    // Keyboard shortcuts
    let st = state.clone();
    win.connect_key_press_event(move |_, event| {
        let ctrl = event.state().contains(gdk::ModifierType::CONTROL_MASK);
        let shift = event.state().contains(gdk::ModifierType::SHIFT_MASK);
        let key = event.keyval();
        if ctrl && matches!(key, gdk::keys::constants::o | gdk::keys::constants::O) {
            st.open_dialog();
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::f | gdk::keys::constants::F) {
            st.open_search();
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::c | gdk::keys::constants::C) {
            if st.data.kind.get().is_paged() {
                st.copy_selection();
            } else if st.data.kind.get().is_image() {
                st.copy_image();
            }
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::z | gdk::keys::constants::Z) {
            if shift {
                st.pdf_redo();
            } else {
                st.pdf_undo();
            }
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::y | gdk::keys::constants::Y) {
            st.pdf_redo();
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::_0 | gdk::keys::constants::KP_0) {
            st.reset_view();
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::plus | gdk::keys::constants::equal | gdk::keys::constants::KP_Add) {
            st.zoom_in();
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::keys::constants::minus | gdk::keys::constants::KP_Subtract) {
            st.zoom_out();
            return glib::Propagation::Stop;
        }
        match key {
            gdk::keys::constants::Left => {
                st.step_gallery(-1);
                glib::Propagation::Stop
            }
            gdk::keys::constants::Right => {
                st.step_gallery(1);
                glib::Propagation::Stop
            }
            gdk::keys::constants::Page_Down => {
                if st.data.kind.get().is_paged() {
                    st.step_page(1);
                } else {
                    st.step_gallery(1);
                }
                glib::Propagation::Stop
            }
            gdk::keys::constants::Page_Up => {
                if st.data.kind.get().is_paged() {
                    st.step_page(-1);
                } else {
                    st.step_gallery(-1);
                }
                glib::Propagation::Stop
            }
            gdk::keys::constants::plus | gdk::keys::constants::equal | gdk::keys::constants::KP_Add => {
                st.zoom_in();
                glib::Propagation::Stop
            }
            gdk::keys::constants::minus | gdk::keys::constants::KP_Subtract => {
                st.zoom_out();
                glib::Propagation::Stop
            }
            gdk::keys::constants::_0 | gdk::keys::constants::KP_0 => {
                st.actual_size();
                glib::Propagation::Stop
            }
            gdk::keys::constants::f | gdk::keys::constants::F => {
                st.fit_current();
                glib::Propagation::Stop
            }
            gdk::keys::constants::r | gdk::keys::constants::R => {
                st.rotate(if shift { -1 } else { 1 });
                glib::Propagation::Stop
            }
            gdk::keys::constants::h | gdk::keys::constants::H => {
                st.toggle_flip(true);
                glib::Propagation::Stop
            }
            gdk::keys::constants::v | gdk::keys::constants::V => {
                st.toggle_flip(false);
                glib::Propagation::Stop
            }
            gdk::keys::constants::i | gdk::keys::constants::I => {
                st.update_info_card();
                let show = !st.info_card.is_visible();
                if show {
                    reveal(&st.info_card);
                    st.update_info_card();
                } else {
                    st.info_card.set_visible(false);
                }
                glib::Propagation::Stop
            }
            gdk::keys::constants::space => {
                if st.data.slideshow_active.get() {
                    st.toggle_slideshow_pause();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
            gdk::keys::constants::Escape => {
                if st.data.slideshow_active.get() {
                    st.stop_slideshow();
                    return glib::Propagation::Stop;
                }
                if st.data.search_open.get() {
                    st.close_search();
                    return glib::Propagation::Stop;
                }
                if st.info_card.is_visible() {
                    st.info_card.set_visible(false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
            gdk::keys::constants::F11 => {
                st.toggle_fullscreen();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });

    let targets = gtk::TargetList::new(&[gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::empty(), 0)]);
    win.drag_dest_set_target_list(Some(&targets));
    let st = state.clone();
    win.connect_drag_data_received(move |_, _, _, _, data, _, _| {
        if let Some(uri) = data.uris().first() {
            if let Ok((path, _)) = glib::filename_from_uri(uri) {
                st.load_path(path);
            }
        }
    });

    preferences::repaint_on_change(&canvas);

    if let Some(path) = initial {
        let st = state.clone();
        glib::idle_add_local_once(move || st.load_path(path));
    }

    glass
}

