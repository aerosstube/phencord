//! `Builder` select dropdowns, native `Mana::Select`, text inputs, and multi-line textareas.

use crate::native_input::{self, InputField};

use super::actions::{rc_for_action, Action};
use super::builder::Builder;
use super::callbacks::SELECT_FN_VTBL;
use super::raw_div::{intern, RawDiv, RawSelect, RawSelectOption, SharedString};
use super::style::{
    gpui_frac, gpui_px, write_bg_solid, write_edges_px, write_height, write_opt_f32,
    write_opt_hsla, write_size, write_width, CURSOR_IBEAM, CURSOR_POINTER, FOCUS_RING_BLUE,
    OVERFLOW_HIDDEN, SELECT_HIGHLIGHT_BG,
};

impl Builder {
    /// Discord Phoenix's ACTUAL NATIVE `Mana::Select` dropdown widget (identical to Language / Voice
    /// dropdowns in Discord Settings: floating popover over content below, blue focus ring, animated
    /// chevron rotation, scrollbar, hover highlights, keyboard navigation, and checkmark).
    pub(super) fn native_select(
        &self,
        id: &str,
        placeholder: &str,
        selected_value: &str,
        options: &[(String, String)],
        action: Action,
    ) -> Option<RawDiv> {
        let (
            Some(select_new),
            Some(select_options),
            Some(div_child_select),
            Some(sel_off),
            Some(ph_off),
            Some(chg_off),
        ) = (
            self.sym.select_new,
            self.sym.select_options,
            self.sym.div_child_select,
            self.sym.select_selected_off,
            self.sym.select_placeholder_off,
            self.sym.select_on_change_off,
        )
        else {
            return None;
        };

        let id_s = intern(id);
        let mut sel = RawSelect::zeroed();
        unsafe { select_new(&raw mut sel, id_s.as_ptr(), id_s.len()) };

        let raw_opts: Vec<RawSelectOption> = options
            .iter()
            .map(|(val, lbl)| RawSelectOption::new(val, lbl))
            .collect();
        let start = raw_opts.as_ptr();
        let end = unsafe { start.add(raw_opts.len()) };
        let mut sel_with_opts = RawSelect::zeroed();
        unsafe { select_options(&raw mut sel_with_opts, &raw mut sel, start, end) };

        if !selected_value.is_empty() {
            sel_with_opts.put(sel_off, SharedString::from_interned(selected_value));
        }
        if !placeholder.is_empty() {
            sel_with_opts.put(ph_off, SharedString::from_interned(placeholder));
        }
        let rc_ptr = rc_for_action(action);
        sel_with_opts.put(chg_off, rc_ptr);
        sel_with_opts.put(chg_off + 8, &raw const SELECT_FN_VTBL);

        let mut wrap = self.v_stack(0.0);
        let mut out = RawDiv::zeroed();
        unsafe { div_child_select(&raw mut out, &raw mut wrap, &raw mut sel_with_opts) };
        Some(out)
    }

    /// Fallback Select dropdown used only if native `Mana::Select` symbols were unavailable.
    pub(super) fn select_dropdown(
        &self,
        id: &str,
        select_id: u8,
        open: bool,
        current_label: &str,
        options: Vec<(String, bool, Action)>,
    ) -> RawDiv {
        let ic = self.sym.icons.as_ref();
        let mut wrap = self.v_stack(6.0);

        // Full-width Select trigger box
        let mut trigger = self.h_row(8.0, true, false);
        trigger = self.style_div(trigger, |p, st| unsafe {
            write_size(p, st.size, gpui_frac(1.0), gpui_px(40.0));
            write_edges_px(p, st.padding, 0.0, 10.0, 0.0, 14.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if open { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if open {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.mouse_cursor) = CURSOR_POINTER;
        });
        trigger = self.push_div(
            trigger,
            self.text_line(current_label, 14.0, None, self.pal.text_primary),
        );
        trigger = self.push_button(
            trigger,
            self.icon_glyph(
                &format!("{id}-chev"),
                ic.map(|i| if open { i.chevron_up } else { i.chevron_down }),
                if open { "⌃" } else { "⌄" },
            ),
        );
        trigger = self.on_mouse_down_action(trigger, Action::ToggleSelect(select_id));
        wrap = self.push_div(wrap, trigger);

        if open {
            let list_h = ((options.len() as f32) * 38.0 + 10.0).min(216.0);
            let mut menu_shell = self.v_stack(0.0);
            menu_shell = self.style_div(menu_shell, |p, st| unsafe {
                write_size(p, st.size, gpui_frac(1.0), gpui_px(list_h));
                write_opt_f32(p, st.flex_shrink, 0.0);
                write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
                write_edges_px(p, st.border_widths, 1.0, 1.0, 1.0, 1.0);
                write_bg_solid(p, st.background, self.pal.modal_bg);
                write_opt_hsla(p, st.border_color, self.pal.modal_border);
                *p.add(st.overflow) = OVERFLOW_HIDDEN;
                *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            });

            let mut list = self.scroll_v_stack(&format!("{id}-list"), 2.0, 4.0, 4.0);
            for (idx, (label, selected, act)) in options.into_iter().enumerate() {
                let mut row = self.h_row(8.0, true, false);
                row = self.style_div(row, |p, st| unsafe {
                    write_size(p, st.size, gpui_frac(1.0), gpui_px(36.0));
                    write_opt_f32(p, st.flex_shrink, 0.0);
                    write_edges_px(p, st.padding, 0.0, 10.0, 0.0, 12.0);
                    write_edges_px(p, st.corner_radii, 6.0, 6.0, 6.0, 6.0);
                    if selected {
                        write_bg_solid(p, st.background, self.pal.card_bg_subtle);
                    }
                    *p.add(st.mouse_cursor) = CURSOR_POINTER;
                });
                row = self.push_div(
                    row,
                    self.text_line(
                        &label,
                        14.0,
                        selected.then_some(600.0),
                        if selected {
                            self.pal.text_strong
                        } else {
                            self.pal.text_primary
                        },
                    ),
                );
                if selected {
                    row = self.push_button(
                        row,
                        self.icon_glyph(&format!("{id}-chk-{idx}"), ic.map(|i| i.check), "✓"),
                    );
                }
                row = self.on_mouse_down_action(row, act);
                list = self.push_div(list, row);
            }
            menu_shell = self.push_stateful_div(menu_shell, list);
            wrap = self.push_div(wrap, menu_shell);
        }

        wrap
    }

    /// Native in-Discord full-width text input box (click to focus, type & Cmd/Ctrl+V paste live).
    pub(super) fn text_input(
        &self,
        field: InputField,
        saved_value: &str,
        placeholder: &str,
    ) -> RawDiv {
        let focused = native_input::is_focused(field);
        let select_all = native_input::is_select_all(field);
        let value = native_input::display_value(field, saved_value);

        let mut box_div = self.h_row(4.0, false, false);
        box_div = self.style_div(box_div, |p, st| unsafe {
            write_size(p, st.size, gpui_frac(1.0), gpui_px(40.0));
            write_edges_px(p, st.padding, 0.0, 12.0, 0.0, 12.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if focused { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if focused {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.overflow) = OVERFLOW_HIDDEN;
            *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            *p.add(st.mouse_cursor) = CURSOR_IBEAM;
        });

        let text_el = if focused {
            if select_all && !value.is_empty() {
                let mut hl = self.style_div(self.raw_div(), |p, st| unsafe {
                    write_edges_px(p, st.padding, 2.0, 4.0, 2.0, 4.0);
                    write_edges_px(p, st.corner_radii, 4.0, 4.0, 4.0, 4.0);
                    write_bg_solid(p, st.background, SELECT_HIGHLIGHT_BG);
                });
                hl = self.push_div(hl, self.text_line(&value, 14.0, None, self.pal.text_strong));
                hl
            } else {
                self.text_line(&format!("{value}|"), 14.0, None, self.pal.text_strong)
            }
        } else if value.is_empty() {
            self.text_line(placeholder, 14.0, None, self.pal.text_muted)
        } else {
            self.text_line(&value, 14.0, None, self.pal.text_primary)
        };

        box_div = self.push_div(box_div, text_el);
        self.on_mouse_down_action(box_div, Action::FocusInput(field))
    }

    /// Native in-Discord full-width text input bound to a specific `(plugin_id, setting_key)`.
    pub(super) fn text_input_plugin_setting(
        &self,
        plugin_id: &str,
        setting_key: &str,
        saved_value: &str,
        placeholder: &str,
    ) -> RawDiv {
        let focused = native_input::is_plugin_setting_focused(plugin_id, setting_key);
        let select_all = focused && native_input::is_select_all(InputField::PluginSettingText);
        let value = native_input::display_plugin_setting(plugin_id, setting_key, saved_value);

        let mut box_div = self.h_row(4.0, false, false);
        box_div = self.style_div(box_div, |p, st| unsafe {
            write_size(p, st.size, gpui_frac(1.0), gpui_px(40.0));
            write_edges_px(p, st.padding, 0.0, 12.0, 0.0, 12.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if focused { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if focused {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.overflow) = OVERFLOW_HIDDEN;
            *p.add(st.overflow + 1) = OVERFLOW_HIDDEN;
            *p.add(st.mouse_cursor) = CURSOR_IBEAM;
        });

        let text_el = if focused {
            if select_all && !value.is_empty() {
                let mut hl = self.style_div(self.raw_div(), |p, st| unsafe {
                    write_edges_px(p, st.padding, 2.0, 4.0, 2.0, 4.0);
                    write_edges_px(p, st.corner_radii, 4.0, 4.0, 4.0, 4.0);
                    write_bg_solid(p, st.background, SELECT_HIGHLIGHT_BG);
                });
                hl = self.push_div(hl, self.text_line(&value, 14.0, None, self.pal.text_strong));
                hl
            } else {
                self.text_line(&format!("{value}|"), 14.0, None, self.pal.text_strong)
            }
        } else if value.is_empty() {
            self.text_line(placeholder, 14.0, None, self.pal.text_muted)
        } else {
            self.text_line(&value, 14.0, None, self.pal.text_primary)
        };

        box_div = self.push_div(box_div, text_el);
        self.on_mouse_down_action(
            box_div,
            Action::FocusPluginSettingText(plugin_id.to_owned(), setting_key.to_owned()),
        )
    }

    /// Native in-Discord full-width multi-line textarea (matches Vencord Online Themes `<textarea>` 1-to-1).
    pub(super) fn text_area(
        &self,
        field: InputField,
        saved_value: &str,
        placeholder: &str,
        min_h: f32,
    ) -> RawDiv {
        let focused = native_input::is_focused(field);
        let value = native_input::display_value(field, saved_value);

        let mut box_div = self.v_stack(4.0);
        box_div = self.style_div(box_div, |p, st| unsafe {
            write_width(p, st.size, gpui_frac(1.0));
            write_height(p, st.min_size, gpui_px(min_h));
            write_edges_px(p, st.padding, 12.0, 14.0, 12.0, 14.0);
            write_edges_px(p, st.corner_radii, 8.0, 8.0, 8.0, 8.0);
            let bw = if focused { 1.5 } else { 1.0 };
            write_edges_px(p, st.border_widths, bw, bw, bw, bw);
            write_bg_solid(p, st.background, self.pal.input_bg);
            write_opt_hsla(
                p,
                st.border_color,
                if focused {
                    FOCUS_RING_BLUE
                } else {
                    self.pal.card_border
                },
            );
            *p.add(st.mouse_cursor) = CURSOR_IBEAM;
        });

        if value.is_empty() && !focused {
            box_div = self.push_div(
                box_div,
                self.text_line(placeholder, 14.0, None, self.pal.text_muted),
            );
        } else {
            let lines: Vec<&str> = value.split('\n').collect();
            let last_idx = lines.len().saturating_sub(1);
            for (idx, line) in lines.into_iter().enumerate() {
                let text = if focused && idx == last_idx {
                    format!("{line}|")
                } else if line.is_empty() {
                    " ".to_owned()
                } else {
                    line.to_owned()
                };
                let color = if focused {
                    self.pal.text_strong
                } else {
                    self.pal.text_primary
                };
                box_div = self.push_div(box_div, self.text_line(&text, 13.5, None, color));
            }
        }
        self.on_mouse_down_action(box_div, Action::FocusInput(field))
    }
}
