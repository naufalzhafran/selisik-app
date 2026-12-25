//! The four built-in themes. Values are the Electron app's, with every CSS
//! variable resolved. Field names follow its CSS variables.

mod default;
mod dracula;
mod github;
mod solarized;

use gpui_kit::{Background, Hsla, rgba};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeId {
    #[default]
    Default,
    Dracula,
    Github,
    Solarized,
}

impl ThemeId {
    pub const ALL: [Self; 4] = [Self::Default, Self::Dracula, Self::Github, Self::Solarized];

    /// How the theme is stored in the settings.
    pub fn id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Dracula => "dracula",
            Self::Github => "github",
            Self::Solarized => "solarized",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Dracula => "Dracula",
            Self::Github => "GitHub",
            Self::Solarized => "Solarized",
        }
    }

    /// Unknown ids give the default theme.
    pub fn from_id(id: &str) -> Self {
        let mut all = Self::ALL.into_iter();
        all.find(|theme| theme.id() == id).unwrap_or_default()
    }

    pub fn theme(self, dark: bool) -> &'static Theme {
        match (self, dark) {
            (Self::Default, false) => &default::LIGHT,
            (Self::Default, true) => &default::DARK,
            (Self::Dracula, false) => &dracula::LIGHT,
            (Self::Dracula, true) => &dracula::DARK,
            (Self::Github, false) => &github::LIGHT,
            (Self::Github, true) => &github::DARK,
            (Self::Solarized, false) => &solarized::LIGHT,
            (Self::Solarized, true) => &solarized::DARK,
        }
    }
}

/// `0xRRGGBBAA`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u32);

impl Color {
    pub const TRANSPARENT: Self = Self(0);

    /// The same color with another opacity, from 0 to 1.
    pub fn alpha(self, alpha: f32) -> Self {
        let alpha = (alpha.clamp(0., 1.) * 255.).round() as u32;
        Self(self.0 & 0xffff_ff00 | alpha)
    }
}

impl From<Color> for Hsla {
    fn from(color: Color) -> Self {
        rgba(color.0).into()
    }
}

impl From<Color> for Background {
    fn from(color: Color) -> Self {
        Hsla::from(color).into()
    }
}

/// Twelve steps of one color, from background to strong text:
/// 1–2 app background, 3–5 control background (normal, hover, active),
/// 6–8 borders (subtle, normal, hover), 9–10 solid fill (normal, hover),
/// 11–12 text (normal, strong).
#[derive(Clone, Debug)]
pub struct Scale {
    solid: [Color; 12],
    alpha: [Color; 12],
    /// Text on top of step 9.
    pub contrast: Color,
}

impl Scale {
    /// `step` is 1 to 12.
    pub fn solid(&self, step: usize) -> Color {
        self.solid[step - 1]
    }

    /// Looks like [`Self::solid`] on the app background, but lets what is
    /// below show through.
    pub fn alpha(&self, step: usize) -> Color {
        self.alpha[step - 1]
    }
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub gray: Scale,
    /// The accent color.
    pub primary: Scale,
    /// Also for danger and errors.
    pub red: Scale,
    /// Also for warnings.
    pub orange: Scale,
    pub yellow: Scale,
    /// Also for success.
    pub green: Scale,
    /// Also for information.
    pub blue: Scale,
    pub purple: Scale,
    pub pink: Scale,
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub palette: Palette,
    pub editor_font_weight: u16,
    pub background: Color,
    pub app_bg: Color,
    pub app_fg: Color,
    pub focus_ring: Color,
    pub btn_fg: Color,
    pub btn_fg_hover: Color,
    pub btn_bg: Color,
    pub btn_bg_hover: Color,
    pub btn_flat_fg: Color,
    pub btn_flat_fg_hover: Color,
    pub btn_flat_bg: Color,
    pub btn_flat_bg_hover: Color,
    pub btn_primary_fg: Color,
    pub btn_primary_bg: Color,
    pub btn_primary_bg_hover: Color,
    pub btn_icon_fg: Color,
    pub btn_icon_fg_hover: Color,
    pub input_bg: Color,
    pub input_fg: Color,
    pub input_border: Color,
    pub input_border_focus: Color,
    pub checkbox_border: Color,
    pub checkbox_bg: Color,
    pub checkbox_checked_bg: Color,
    pub checkbox_checked_fg: Color,
    pub link_fg: Color,
    pub selection_bg: Color,
    pub selection_fg: Color,
    pub scrollbar_track: Color,
    pub scrollbar_thumb: Color,
    pub titlebar_bg: Color,
    pub titlebar_fg: Color,
    pub titlebar_inactive_bg: Color,
    pub titlebar_inactive_fg: Color,
    pub sidebar_bg: Color,
    pub sidebar_fg: Color,
    pub sidebar_rail_bg: Color,
    pub sidebar_rail_fg: Color,
    pub sidebar_rail_fg_hover: Color,
    pub sidebar_rail_active_fg: Color,
    pub sidebar_rail_active_bg: Color,
    pub sidebar_rail_border: Color,
    pub panel_bg: Color,
    pub panel_fg: Color,
    pub panel_bg_hover: Color,
    pub menu_bg: Color,
    pub menu_fg: Color,
    pub menu_bg_hover: Color,
    pub gutter_border: Color,
    pub query_editor_gutter_border: Color,
    pub primary_sidebar_gutter_border: Color,
    pub secondary_sidebar_gutter_border: Color,
    pub connection_form_card_bg: Color,
    pub notif_bg: Color,
    pub notif_fg: Color,
    pub notif_info_fg: Color,
    pub notif_success_fg: Color,
    pub notif_warning_fg: Color,
    pub notif_error_fg: Color,
    pub notif_close_fg: Color,
    pub notif_close_fg_hover: Color,
    pub overlay_bg: Color,
    pub overlay_subtle_bg: Color,
    pub nav_pills_line: Color,
    pub nav_pill_fg: Color,
    pub nav_pill_fg_hover: Color,
    pub nav_pill_line_hover: Color,
    pub nav_pill_active_fg: Color,
    pub nav_pill_active_line: Color,
    pub tree_guide_border: Color,
    pub tree_guide_border_hover: Color,
    pub icon_table_fg: Color,
    pub icon_view_fg: Color,
    pub icon_materialized_view_fg: Color,
    pub icon_schema_fg: Color,
    pub icon_routine_fg: Color,
    pub icon_function_fg: Color,
    pub icon_procedure_fg: Color,
    pub icon_aggregate_fg: Color,
    pub icon_window_fg: Color,
    pub icon_query_fg: Color,
    pub table_bg: Color,
    pub table_fg: Color,
    pub table_header_line: Color,
    pub table_header_highlight_bg: Color,
    pub table_header_highlight_fg: Color,
    pub table_header_selected_bg: Color,
    pub table_header_selected_fg: Color,
    pub table_row_header_line: Color,
    pub table_row_odd_bg: Color,
    pub table_row_even_bg: Color,
    pub table_row_added_bg: Color,
    pub table_row_deleted_bg: Color,
    pub table_row_error_bg: Color,
    pub table_cell_fg: Color,
    pub table_cell_readonly_fg: Color,
    pub table_cell_bg_hover: Color,
    pub table_cell_selected_bg: Color,
    pub table_cell_editing_bg: Color,
    pub table_cell_edited_bg: Color,
    pub table_cell_binary_fg: Color,
    pub table_range_border: Color,
    pub table_range_handle_bg: Color,
    pub table_resize_guide_bg: Color,
    pub table_filter_bg: Color,
    pub alert_bg: Color,
    pub alert_fg: Color,
    pub kbd_bg: Color,
    pub kbd_fg: Color,
    pub kbd_border: Color,
    pub badge_flat_bg: Color,
    pub badge_flat_fg: Color,
    pub badge_primary_bg: Color,
    pub badge_primary_fg: Color,
    pub statusbar_bg: Color,
    pub statusbar_fg: Color,
    pub tabs_header_bg: Color,
    pub tab_fg: Color,
    pub tab_bg: Color,
    pub tab_active_fg: Color,
    pub tab_active_bg: Color,
    pub bottom_panel_bg: Color,
    pub editor_bg: Color,
    pub editor_fg: Color,
    pub editor_cursor_bg: Color,
    pub editor_selected_bg: Color,
    pub editor_activeline_bg: Color,
    pub editor_activeline_gutter_bg: Color,
    pub editor_focused_outline: Color,
    pub editor_highlight_bg: Color,
    pub editor_error_bg: Color,
    pub editor_error_fg: Color,
    pub editor_gutter_bg: Color,
    pub editor_gutter_border: Color,
    pub editor_linenumber_fg: Color,
    pub editor_linenumber_active_fg: Color,
    pub editor_foldgutter_fg: Color,
    pub editor_foldgutter_fg_hover: Color,
    pub editor_indent_marker_bg: Color,
    pub editor_indent_marker_active_bg: Color,
    pub editor_guttermarker_subtle_fg: Color,
    pub editor_matchingselection_bg: Color,
    pub editor_searchmatch_bg: Color,
    pub editor_searchmatch_selected_bg: Color,
    pub editor_diff_inserted_bg: Color,
    pub editor_diff_inserted_text_bg: Color,
    pub editor_diff_inserted_gutter_bg: Color,
    pub editor_diff_deleted_bg: Color,
    pub editor_diff_deleted_text_bg: Color,
    pub editor_diff_deleted_gutter_bg: Color,
    pub editor_diff_collapsed_bg: Color,
    pub editor_vim_panel_insert_bg: Color,
    pub editor_vim_panel_insert_fg: Color,
    pub editor_vim_panel_visual_bg: Color,
    pub editor_vim_panel_visual_fg: Color,
    pub editor_vim_panel_replace_bg: Color,
    pub editor_vim_panel_replace_fg: Color,
    pub editor_vim_panel_border: Color,
    pub editor_keyword_fg: Color,
    pub editor_operator_keyword_fg: Color,
    pub editor_standard_fg: Color,
    pub editor_string_fg: Color,
    pub editor_special_string_fg: Color,
    pub editor_number_fg: Color,
    pub editor_bool_fg: Color,
    pub editor_null_fg: Color,
    pub editor_variable_fg: Color,
    pub editor_variable_name_fg: Color,
    pub editor_property_fg: Color,
    pub editor_property_name_fg: Color,
    pub editor_sql_field_fg: Color,
    pub editor_sql_alias_fg: Color,
    pub editor_name_fg: Color,
    pub editor_function_fg: Color,
    pub editor_type_fg: Color,
    pub editor_type_name_fg: Color,
    pub editor_link_fg: Color,
    pub editor_url_fg: Color,
    pub editor_deleted_fg: Color,
    pub editor_comment_fg: Color,
    pub editor_bracket_fg: Color,
    pub editor_operator_fg: Color,
    pub editor_punctuation_fg: Color,
    pub editor_separator_fg: Color,
    pub editor_matchingbracket_fg: Color,
    pub editor_matchingbracket_bg: Color,
    pub editor_fatcursor_bg: Color,
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn ids_round_trip_and_unknown_ids_are_the_default() {
        for theme in ThemeId::ALL {
            assert_eq!(ThemeId::from_id(theme.id()), theme);
        }
        assert_eq!(ThemeId::from_id("custom"), ThemeId::Default);
    }

    #[test]
    fn dark_and_light_are_not_mixed_up() {
        let brightness = |color: Color| Hsla::from(color).l;
        for theme in ThemeId::ALL {
            assert!(brightness(theme.theme(true).background) < 0.3);
            assert!(brightness(theme.theme(false).background) > 0.7);
            for dark in [true, false] {
                let theme = theme.theme(dark);
                let difference = brightness(theme.editor_fg) - brightness(theme.editor_bg);
                assert!(difference.abs() > 0.3);
            }
        }
    }

    #[test]
    fn alpha_keeps_the_color() {
        assert_eq!(Color(0x1122_3344).alpha(1.), Color(0x1122_33ff));
        assert_eq!(Color(0x1122_3344).alpha(0.), Color(0x1122_3300));
    }
}
