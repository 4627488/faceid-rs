//! Minimal zero-dependency C FFI bindings to GTK 4, GDK 4, and Libadwaita 1.

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{CString, c_char, c_int, c_uint, c_void};

pub type GObject = c_void;
pub type GBytes = c_void;
pub type GdkTexture = c_void;
pub type GtkWidget = c_void;
pub type GtkWindow = c_void;
pub type GtkTextBuffer = c_void;
pub type AdwApplication = c_void;
pub type AdwPreferencesPage = c_void;
pub type AdwPreferencesGroup = c_void;
pub type AdwActionRow = c_void;
pub type AdwToastOverlay = c_void;
pub type AdwToast = c_void;
pub type GApplication = c_void;

pub const G_APPLICATION_DEFAULT_FLAGS: c_int = 0;
pub const GTK_ALIGN_CENTER: c_int = 3;
pub const GTK_WRAP_WORD_CHAR: c_int = 3;
pub const GTK_ORIENTATION_HORIZONTAL: c_int = 0;
pub const GTK_ORIENTATION_VERTICAL: c_int = 1;
pub const GTK_SELECTION_NONE: c_int = 0;
pub const GTK_CONTENT_FIT_CONTAIN: c_int = 1;
pub const ADW_VIEW_SWITCHER_POLICY_WIDE: c_int = 1;
pub const GDK_MEMORY_R8G8B8: c_int = 7;

#[repr(C)]
pub struct GtkTextIter {
    _opaque: [u8; 80],
}

impl Default for GtkTextIter {
    fn default() -> Self {
        Self { _opaque: [0u8; 80] }
    }
}

unsafe extern "C" {
    // GLib / GObject / GIO
    pub fn g_application_run(
        application: *mut GApplication,
        argc: c_int,
        argv: *mut *mut c_char,
    ) -> c_int;
    pub fn g_object_unref(object: *mut c_void);
    pub fn g_bytes_new(data: *const c_void, size: usize) -> *mut GBytes;
    pub fn g_bytes_unref(bytes: *mut GBytes);
    pub fn g_signal_connect_data(
        instance: *mut c_void,
        detailed_signal: *const c_char,
        c_handler: *const c_void,
        data: *mut c_void,
        destroy_data: *const c_void,
        connect_flags: c_uint,
    ) -> usize;
    pub fn g_idle_add(
        function: extern "C" fn(*mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_uint;
    pub fn g_timeout_add(
        interval_ms: c_uint,
        function: extern "C" fn(*mut c_void) -> c_int,
        data: *mut c_void,
    ) -> c_uint;

    // GDK 4
    pub fn gdk_memory_texture_new(
        width: c_int,
        height: c_int,
        format: c_int,
        bytes: *mut GBytes,
        stride: usize,
    ) -> *mut GdkTexture;

    // Libadwaita
    pub fn adw_application_new(
        application_id: *const c_char,
        flags: c_int,
    ) -> *mut AdwApplication;
    pub fn adw_application_window_new(app: *mut AdwApplication) -> *mut GtkWidget;
    pub fn adw_application_window_set_content(window: *mut GtkWidget, content: *mut GtkWidget);
    pub fn adw_toolbar_view_new() -> *mut GtkWidget;
    pub fn adw_toolbar_view_add_top_bar(view: *mut GtkWidget, widget: *mut GtkWidget);
    pub fn adw_toolbar_view_set_content(view: *mut GtkWidget, content: *mut GtkWidget);
    pub fn adw_header_bar_new() -> *mut GtkWidget;
    pub fn adw_header_bar_set_title_widget(bar: *mut GtkWidget, title: *mut GtkWidget);
    pub fn adw_header_bar_pack_end(bar: *mut GtkWidget, child: *mut GtkWidget);
    pub fn adw_toast_overlay_new() -> *mut AdwToastOverlay;
    pub fn adw_toast_overlay_set_child(overlay: *mut AdwToastOverlay, child: *mut GtkWidget);
    pub fn adw_toast_overlay_add_toast(overlay: *mut AdwToastOverlay, toast: *mut AdwToast);
    pub fn adw_toast_new(title: *const c_char) -> *mut AdwToast;
    pub fn adw_preferences_page_new() -> *mut AdwPreferencesPage;
    pub fn adw_preferences_page_add(page: *mut AdwPreferencesPage, group: *mut AdwPreferencesGroup);
    pub fn adw_preferences_group_new() -> *mut AdwPreferencesGroup;
    pub fn adw_preferences_group_set_title(group: *mut AdwPreferencesGroup, title: *const c_char);
    pub fn adw_preferences_group_set_description(
        group: *mut AdwPreferencesGroup,
        description: *const c_char,
    );
    pub fn adw_preferences_group_add(group: *mut AdwPreferencesGroup, child: *mut GtkWidget);
    pub fn adw_action_row_new() -> *mut AdwActionRow;
    pub fn adw_preferences_row_set_title(row: *mut GtkWidget, title: *const c_char);
    pub fn adw_action_row_set_subtitle(row: *mut AdwActionRow, subtitle: *const c_char);
    pub fn adw_action_row_add_suffix(row: *mut AdwActionRow, widget: *mut GtkWidget);
    pub fn adw_combo_row_new() -> *mut GtkWidget;
    pub fn adw_combo_row_set_model(row: *mut GtkWidget, model: *mut c_void);
    pub fn adw_combo_row_set_selected(row: *mut GtkWidget, position: c_uint);
    pub fn adw_combo_row_get_selected(row: *mut GtkWidget) -> c_uint;
    pub fn adw_view_stack_new() -> *mut GtkWidget;
    pub fn adw_view_stack_add_titled_with_icon(
        stack: *mut GtkWidget,
        child: *mut GtkWidget,
        name: *const c_char,
        title: *const c_char,
        icon_name: *const c_char,
    ) -> *mut c_void;
    pub fn adw_view_switcher_new() -> *mut GtkWidget;
    pub fn adw_view_switcher_set_stack(switcher: *mut GtkWidget, stack: *mut GtkWidget);
    pub fn adw_view_switcher_set_policy(switcher: *mut GtkWidget, policy: c_int);

    // GTK 4
    pub fn gtk_window_set_title(window: *mut GtkWindow, title: *const c_char);
    pub fn gtk_window_set_default_size(window: *mut GtkWindow, width: c_int, height: c_int);
    pub fn gtk_window_present(window: *mut GtkWindow);
    pub fn gtk_box_new(orientation: c_int, spacing: c_int) -> *mut GtkWidget;
    pub fn gtk_box_append(box_: *mut GtkWidget, child: *mut GtkWidget);
    pub fn gtk_widget_set_vexpand(widget: *mut GtkWidget, expand: c_int);
    pub fn gtk_widget_set_hexpand(widget: *mut GtkWidget, expand: c_int);
    pub fn gtk_widget_set_size_request(widget: *mut GtkWidget, width: c_int, height: c_int);
    pub fn gtk_string_list_new(strings: *const *const c_char) -> *mut c_void;
    pub fn gtk_picture_new() -> *mut GtkWidget;
    pub fn gtk_picture_set_paintable(picture: *mut GtkWidget, paintable: *mut c_void);
    pub fn gtk_picture_set_can_shrink(picture: *mut GtkWidget, can_shrink: c_int);
    pub fn gtk_picture_set_content_fit(picture: *mut GtkWidget, content_fit: c_int);
    pub fn gtk_widget_set_visible(widget: *mut GtkWidget, visible: c_int);
    pub fn gtk_widget_set_halign(widget: *mut GtkWidget, align: c_int);
    pub fn gtk_progress_bar_new() -> *mut GtkWidget;
    pub fn gtk_progress_bar_set_fraction(pbar: *mut GtkWidget, fraction: f64);
    pub fn gtk_progress_bar_set_text(pbar: *mut GtkWidget, text: *const c_char);
    pub fn gtk_progress_bar_set_show_text(pbar: *mut GtkWidget, show_text: c_int);
    pub fn gtk_list_box_new() -> *mut GtkWidget;
    pub fn gtk_list_box_append(box_: *mut GtkWidget, child: *mut GtkWidget);
    pub fn gtk_list_box_remove_all(box_: *mut GtkWidget);
    pub fn gtk_list_box_set_selection_mode(box_: *mut GtkWidget, mode: c_int);
    pub fn gtk_label_new(str_: *const c_char) -> *mut GtkWidget;
    pub fn gtk_label_set_text(label: *mut GtkWidget, str_: *const c_char);
    pub fn gtk_label_set_xalign(label: *mut GtkWidget, xalign: f32);
    pub fn gtk_button_new_with_label(label: *const c_char) -> *mut GtkWidget;
    pub fn gtk_button_new_from_icon_name(icon_name: *const c_char) -> *mut GtkWidget;
    pub fn gtk_widget_add_css_class(widget: *mut GtkWidget, css_class: *const c_char);
    pub fn gtk_widget_set_valign(widget: *mut GtkWidget, align: c_int);
    pub fn gtk_widget_set_sensitive(widget: *mut GtkWidget, sensitive: c_int);
    pub fn gtk_widget_set_tooltip_text(widget: *mut GtkWidget, text: *const c_char);
    pub fn gtk_widget_set_margin_top(widget: *mut GtkWidget, margin: c_int);
    pub fn gtk_widget_set_margin_bottom(widget: *mut GtkWidget, margin: c_int);
    pub fn gtk_widget_set_margin_start(widget: *mut GtkWidget, margin: c_int);
    pub fn gtk_widget_set_margin_end(widget: *mut GtkWidget, margin: c_int);
    pub fn gtk_spinner_new() -> *mut GtkWidget;
    pub fn gtk_spinner_start(spinner: *mut GtkWidget);
    pub fn gtk_spinner_stop(spinner: *mut GtkWidget);
    pub fn gtk_scrolled_window_new() -> *mut GtkWidget;
    pub fn gtk_scrolled_window_set_child(sw: *mut GtkWidget, child: *mut GtkWidget);
    pub fn gtk_scrolled_window_set_min_content_height(sw: *mut GtkWidget, height: c_int);
    pub fn gtk_text_view_new() -> *mut GtkWidget;
    pub fn gtk_text_view_set_editable(tv: *mut GtkWidget, setting: c_int);
    pub fn gtk_text_view_set_monospace(tv: *mut GtkWidget, monospace: c_int);
    pub fn gtk_text_view_set_wrap_mode(tv: *mut GtkWidget, wrap_mode: c_int);
    pub fn gtk_text_view_get_buffer(tv: *mut GtkWidget) -> *mut GtkTextBuffer;
    pub fn gtk_text_buffer_set_text(buf: *mut GtkTextBuffer, text: *const c_char, len: c_int);
    pub fn gtk_text_buffer_get_end_iter(buf: *mut GtkTextBuffer, iter: *mut GtkTextIter);
    pub fn gtk_text_buffer_insert(
        buf: *mut GtkTextBuffer,
        iter: *mut GtkTextIter,
        text: *const c_char,
        len: c_int,
    );
    pub fn gtk_text_view_scroll_to_iter(
        tv: *mut GtkWidget,
        iter: *mut GtkTextIter,
        within_margin: f64,
        use_align: c_int,
        xalign: f64,
        yalign: f64,
    ) -> c_int;
}

pub fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_else(|_| CString::new("").unwrap())
}
