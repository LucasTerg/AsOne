use std::ops::RangeInclusive;

use egui::{
    Align, Align2, Button, Color32, CornerRadius, CursorIcon, Frame, Id, Key, LayerId, Layout,
    NumExt, Order, Popup, PopupCloseBehavior, Rect, Response, ScrollArea, Sense, Shape, Stroke,
    StrokeKind, TextStyle, Ui, UiBuilder, Vec2, WidgetText, emath::TSTransform, epaint::TextShape,
    lerp, pos2, vec2,
};

use crate::NodePath;
use crate::dock_area::tab_removal::{ForcedRemoval, TabRemoval};
use crate::node::LeafNode;
use crate::tab_viewer::OnCloseResponse;
use crate::{
    DockArea, Node, NodeIndex, Style, SurfaceIndex, TabAddAlign, TabIndex, TabStyle, TabViewer,
    dock_area::{
        drag_and_drop::{DragData, DragDropState, HoverData, TreeComponent},
        state::State,
    },
    utils::{fade_visuals, rect_set_size_centered, rect_stroke_box},
};

/// [AsOne] Horizontal padding inside each tab title on both sides.
const TAB_X_SPACING: f32 = 8.0;

fn tab_body_id(dock_area_id: Id, path: NodePath, tab_id: Id) -> Id {
    dock_area_id.with((path.surface, "surface")).with(tab_id)
}

/// [AsOne] Computes per-tab widths and whether the tab strip overflows `available_width`.
///
/// Each item is `(natural_width, Option<(min_shrink_width, max_width)>)`.
fn solve_tab_widths(
    available_width: f32,
    spacing: f32,
    items: &[(f32, Option<(f32, f32)>)],
) -> (Vec<f32>, bool) {
    if items.is_empty() {
        return (Vec::new(), false);
    }
    let spacing_sum = spacing * (items.len().saturating_sub(1) as f32);
    let mut floors = Vec::with_capacity(items.len());
    let mut ceils = Vec::with_capacity(items.len());
    let mut max_ceil = 0.0_f32;
    for &(natural, bounds) in items {
        match bounds {
            None => {
                floors.push(natural);
                ceils.push(natural);
            }
            Some((min_w, max_w)) => {
                let hi = max_w.max(min_w);
                let floor = natural.min(min_w);
                let ceil = natural.min(hi).max(floor);
                floors.push(floor);
                ceils.push(ceil);
                max_ceil = max_ceil.max(ceil);
            }
        }
    }
    let total_ceil: f32 = spacing_sum + ceils.iter().sum::<f32>();
    if total_ceil <= available_width + 0.5 {
        return (ceils, false);
    }
    let total_floor: f32 = spacing_sum + floors.iter().sum::<f32>();
    if total_floor > available_width + 0.5 {
        return (floors, true);
    }
    let (mut lo, mut hi) = (0.0_f32, max_ceil);
    for _ in 0..16 {
        let mid = 0.5 * (lo + hi);
        let sum: f32 = spacing_sum
            + items
                .iter()
                .enumerate()
                .map(|(i, &(_, b))| {
                    if b.is_some() {
                        ceils[i].min(mid.max(floors[i]))
                    } else {
                        ceils[i]
                    }
                })
                .sum::<f32>();
        if sum <= available_width {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let widths = items
        .iter()
        .enumerate()
        .map(|(i, &(_, b))| {
            if b.is_some() {
                ceils[i].min(lo.max(floors[i]))
            } else {
                ceils[i]
            }
        })
        .collect();
    (widths, false)
}

impl<Tab> DockArea<'_, Tab> {
    pub(super) fn show_leaf(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        path: NodePath,
        tab_viewer: &mut impl TabViewer<Tab = Tab>,
        fade_style: Option<(&Style, f32)>,
    ) {
        assert!(self.dock_state[path].is_leaf());
        let collapsed = self.dock_state[path].is_collapsed();

        let rect = self.dock_state[path]
            .rect()
            .expect("This node must be a leaf");

        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }

        self.tab_bar_bottom = self.dock_state[path]
            .tabs()
            .is_some_and(|tabs| tab_viewer.tab_bar_at_bottom(tabs));
        let layout = if self.tab_bar_bottom {
            Layout::bottom_up(Align::Min).with_cross_justify(true)
        } else {
            Layout::top_down_justified(Align::Min)
        };
        let ui = &mut ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(layout)
                .id_salt((path.node, "node")),
        );
        let spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_clip_rect(rect);

        if self.dock_state[path].tabs_count() == 0 {
            return;
        }

        let leaf = self
            .dock_state
            .leaf(path)
            .expect("This node must be a leaf");
        let tab_bar_hidden = self.hidable_tab_bars && leaf.tab_bar_hidden;
        let style = fade_style.map(|(style, _)| style);

        let tabbar_rect = if !tab_bar_hidden {
            self.tab_bar(ui, state, path, tab_viewer, style, collapsed)
        } else {
            // use the top margin of the tab body as a tab bar
            let style = style.unwrap_or_else(|| self.style.as_ref().unwrap());
            let drag_height = style
                .tab
                .tab_body
                .hidden_tab_bar_drag_height
                .unwrap_or(style.tab.tab_body.inner_margin.top as f32);
            let drag_size = vec2(ui.available_width(), drag_height);
            Rect::from_min_size(ui.cursor().min, drag_size)
        };
        self.tab_body(
            ui,
            state,
            path,
            tab_viewer,
            spacing,
            tabbar_rect,
            fade_style,
            collapsed,
        );

        if tab_bar_hidden {
            self.hidden_tab_bar_controls(ui, state, path, tabbar_rect, style);
        }

        let tabs = self.dock_state[path]
            .tabs_mut()
            .expect("This node must be a leaf here");
        for (tab_index, tab) in tabs.iter_mut().enumerate() {
            if tab_viewer.force_close(tab) {
                self.to_remove.push(TabRemoval::Tab(
                    (path, TabIndex(tab_index)).into(),
                    ForcedRemoval(true),
                ));
            }
        }
    }

    /// Draws controls for the hidden tab bar: a triangle button to show it,
    /// a right-click context menu, and drag handling on the top margin.
    fn hidden_tab_bar_controls(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        path: NodePath,
        tabbar_rect: Rect,
        fade_style: Option<&Style>,
    ) {
        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());
        let btn_size = style.buttons.show_tab_bar_size;
        let btn_expand = style.buttons.show_tab_bar_hover_expand;
        let btn_color = style.buttons.show_tab_bar_color;
        let btn_active_color = style.buttons.show_tab_bar_active_color;

        // register the drag area first so the button takes priority over it
        let drag_id = self
            .id
            .with((path.surface, "surface"))
            .with((path.node, "node"))
            .with("hidden_tab_bar_drag");
        let drag_response = ui.interact(tabbar_rect, drag_id, Sense::click_and_drag());

        // triangle button in the top-left corner to show the tab bar
        let btn_rect = Rect::from_min_size(tabbar_rect.left_top(), Vec2::splat(btn_size));
        let btn_id = self
            .id
            .with((path.surface, "surface"))
            .with((path.node, "node"))
            .with("show_tab_bar_btn");
        let btn_response = ui.interact(btn_rect, btn_id, Sense::click());
        let (draw_rect, color) = if btn_response.hovered() {
            let expanded_size = Vec2::splat(btn_size + btn_expand);
            (
                Rect::from_min_size(btn_rect.left_top(), expanded_size),
                btn_active_color,
            )
        } else {
            (btn_rect, btn_color)
        };
        ui.painter().add(Shape::convex_polygon(
            vec![
                draw_rect.left_top(),
                draw_rect.right_top(),
                draw_rect.left_bottom(),
            ],
            color,
            Stroke::NONE,
        ));
        if btn_response.clicked() {
            self.dock_state[path]
                .get_leaf_mut()
                .expect("This node must be a leaf")
                .tab_bar_hidden = false;
        }

        let on_button = btn_response.hovered() || btn_response.clicked();

        // right-click context menu to show the tab bar
        if self.tab_context_menus && !on_button {
            let show_button = Button::new(
                &self
                    .dock_state
                    .translations
                    .tab_context_menu
                    .show_tab_bar_button,
            );
            drag_response.context_menu(|ui| {
                if ui.add(show_button).clicked() {
                    self.dock_state[path]
                        .get_leaf_mut()
                        .expect("This node must be a leaf")
                        .tab_bar_hidden = false;
                    ui.close();
                }
            });
        }

        // allow tab to be draggable via the top margin of the tab body

        let drag_enabled = style
            .tab
            .tab_body
            .hidden_tab_bar_drag_height
            .is_none_or(|h| h > 0.0);
        if self.draggable_tabs && drag_enabled && !on_button {
            if drag_response.hovered() {
                ui.output_mut(|o| o.cursor_icon = CursorIcon::Grab);
            }
            let is_being_dragged = ui.ctx().is_being_dragged(drag_id)
                && ui.input(|i| i.pointer.is_decidedly_dragging());
            if is_being_dragged {
                ui.output_mut(|o| o.cursor_icon = CursorIcon::Grabbing);
                let active = self.dock_state[path]
                    .get_leaf()
                    .expect("This node must be a leaf")
                    .active;
                self.try_initiate_tab_drag(ui, state, path, active);
            }
        }
    }

    fn tab_bar(
        &mut self,
        ui: &mut Ui,
        state: &mut State,
        path: NodePath,
        tab_viewer: &mut impl TabViewer<Tab = Tab>,
        fade_style: Option<&Style>,
        collapsed: bool,
    ) -> Rect {
        assert!(self.dock_state[path].is_leaf());

        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());
        let (tabbar_outer_rect, tabbar_response) = ui.allocate_exact_size(
            vec2(ui.available_width(), style.tab_bar.height),
            Sense::hover(),
        );
        ui.painter().rect_filled(
            tabbar_outer_rect,
            style.tab_bar.corner_radius,
            style.tab_bar.bg_fill,
        );

        let tabbar_outer_rect = tabbar_outer_rect - style.tab_bar.inner_margin;
        let right_pad = style.tab_bar.right_padding;

        let mut available_width = (tabbar_outer_rect.width() - right_pad).at_least(0.0);
        let scroll_bar_width = tabbar_outer_rect.width();
        if available_width == 0.0 {
            return tabbar_outer_rect;
        }

        // Reserve space for the buttons at the ends of the tab bar.

        if self.show_add_buttons {
            available_width -= Style::TAB_ADD_BUTTON_SIZE;
        }

        if self.show_leaf_close_all_buttons {
            available_width -= Style::TAB_CLOSE_ALL_BUTTON_SIZE;
        }

        if self.show_leaf_collapse_buttons {
            available_width -= Style::TAB_COLLAPSE_BUTTON_SIZE;
        }
        available_width = available_width.at_least(0.0);

        // [AsOne] Measure natural widths & elastic bounds up front so tabs can shrink cleanly
        // before scrolling, and reserve space for the `»` overflow button when needed.
        let fill_tab_bar = style.tab_bar.fill_tab_bar;
        let style_spacing = style.tab.spacing;
        let (tab_widths, show_overflow_menu) = {
            let leaf = self
                .dock_state
                .leaf_mut(path)
                .expect("This node must be a leaf");
            let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());
            let mut specs = Vec::with_capacity(leaf.tabs.len());
            for tab in &mut leaf.tabs {
                let tab_style = tab_viewer.tab_style_override(tab, &style.tab);
                let tab_style = tab_style.as_ref().unwrap_or(&style.tab);
                let closeable = tab_viewer.is_closeable(tab);
                let bounds = tab_viewer.tab_width_bounds(tab);
                let label = tab_viewer.title(tab);
                let galley = label.into_galley(ui, None, f32::INFINITY, TextStyle::Button);
                let close_w = if self.show_close_buttons && closeable {
                    Style::TAB_CLOSE_BUTTON_SIZE.min(style.tab_bar.height)
                } else {
                    0.0
                };
                let natural = tab_style
                    .minimum_width
                    .unwrap_or(0.0)
                    .at_least(galley.size().x + 2.0 * TAB_X_SPACING + close_w);
                specs.push((natural, bounds));
            }
            if fill_tab_bar {
                let each = if leaf.tabs.is_empty() {
                    0.0
                } else {
                    available_width / (leaf.tabs.len() as f32)
                };
                let widths: Vec<f32> = specs.iter().map(|&(n, _)| each.at_least(n)).collect();
                let total = style_spacing * leaf.tabs.len().saturating_sub(1) as f32
                    + widths.iter().sum::<f32>();
                (widths, total > available_width + 0.5 && leaf.tabs.len() > 1)
            } else {
                let (widths, overflow) = solve_tab_widths(available_width, style_spacing, &specs);
                (widths, overflow && leaf.tabs.len() > 1)
            }
        };

        if show_overflow_menu {
            available_width = (available_width - Style::TAB_OVERFLOW_BUTTON_SIZE).at_least(0.0);
        }

        // [AsOne] Auto-scroll the tab bar whenever the active tab changes (e.g. via `»` menu,
        // Ctrl+Tab, Alt+1..9, or clicking on the file list).
        {
            let leaf = self
                .dock_state
                .leaf_mut(path)
                .expect("This node must be a leaf");
            let last_active_id = self
                .id
                .with((path.surface, "surface"))
                .with((path.node, "last_active_tab"));
            let prev_active: Option<TabIndex> = ui.ctx().data(|d| d.get_temp(last_active_id));
            ui.ctx()
                .data_mut(|d| d.insert_temp(last_active_id, leaf.active));
            if prev_active != Some(leaf.active) && leaf.active.0 < tab_widths.len() {
                let tab_left: f32 = tab_widths[..leaf.active.0]
                    .iter()
                    .map(|w| w + style_spacing)
                    .sum();
                let tab_right = tab_left + tab_widths[leaf.active.0];
                if tab_left + leaf.scroll < 0.0 {
                    leaf.scroll = -tab_left;
                } else if tab_right + leaf.scroll > available_width {
                    leaf.scroll = (available_width - tab_right).min(0.0);
                }
            }
        }

        let (actual_width, tab_hovered) = {
            let leaf = self
                .dock_state
                .leaf_mut(path)
                .expect("This node must be a leaf");

            let tabbar_inner_rect = Rect::from_min_size(
                (tabbar_outer_rect.min - pos2(-leaf.scroll, 0.0)
                    + vec2(
                        if self.show_leaf_collapse_buttons {
                            Style::TAB_COLLAPSE_BUTTON_SIZE
                        } else {
                            0.0
                        },
                        0.0,
                    ))
                .to_pos2(),
                vec2(tabbar_outer_rect.width(), tabbar_outer_rect.height()),
            );

            let tabs_ui = &mut ui.new_child(
                UiBuilder::new()
                    .max_rect(tabbar_inner_rect)
                    .layout(Layout::left_to_right(Align::Center))
                    .id_salt("tabs"),
            );

            let mut clip_rect = tabbar_outer_rect;
            clip_rect.set_width(available_width);
            if self.show_leaf_collapse_buttons {
                clip_rect = clip_rect.translate(vec2(Style::TAB_COLLAPSE_BUTTON_SIZE, 0.0));
            }
            tabs_ui.set_clip_rect(clip_rect);

            let tab_hovered = self.tabs(
                tabs_ui,
                state,
                path,
                tab_viewer,
                tabbar_outer_rect,
                &tab_widths,
                fade_style,
            );

            // Draw hline from tab end to edge of tab bar.
            let px = ui.ctx().pixels_per_point().recip();
            let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());

            ui.painter().hline(
                tabs_ui.min_rect().right().min(clip_rect.right())..=tabbar_outer_rect.right(),
                if self.tab_bar_bottom {
                    tabbar_outer_rect.top() + px
                } else {
                    tabbar_outer_rect.bottom() - px
                },
                (px, style.tab_bar.hline_color),
            );

            let add_tab_align = style.buttons.add_tab_align;

            if show_overflow_menu {
                let mut right_offset = right_pad;
                if self.show_leaf_close_all_buttons {
                    right_offset += Style::TAB_CLOSE_ALL_BUTTON_SIZE;
                }
                if self.show_add_buttons && add_tab_align == TabAddAlign::Right {
                    right_offset += Style::TAB_ADD_BUTTON_SIZE;
                }
                self.tab_overflow_menu(
                    ui,
                    path,
                    tab_viewer,
                    tabbar_outer_rect,
                    right_offset,
                    fade_style,
                );
            }

            // Add button at the ends of the tab bar.
            if self.show_add_buttons {
                let offset = right_pad
                    + match add_tab_align {
                        TabAddAlign::Left => {
                            (clip_rect.width() - tabs_ui.min_rect().width()).at_least(0.0)
                        }
                        TabAddAlign::Right => 0.0,
                    }
                    + if self.show_leaf_close_all_buttons {
                        Style::TAB_CLOSE_ALL_BUTTON_SIZE
                    } else {
                        0.0
                    };
                self.tab_plus(ui, path, tab_viewer, tabbar_outer_rect, offset, fade_style);
            }

            if self.show_leaf_close_all_buttons {
                // Current leaf contains non-closable tabs.
                let disabled = self
                    .dock_state
                    .leaf_mut(path)
                    .map(|leaf| !leaf.tabs.iter_mut().all(|tab| tab_viewer.is_closeable(tab)))
                    .expect("This node must be a leaf");

                // Current window contains non-closable tabs.
                let close_window_disabled = disabled
                    || !self.dock_state[path.surface].iter_mut().all(|node| {
                        node.get_leaf_mut().is_none_or(|leaf| {
                            leaf.tabs.iter_mut().all(|tab| tab_viewer.is_closeable(tab))
                        })
                    });

                self.tab_close_all(
                    ui,
                    path,
                    tabbar_outer_rect,
                    fade_style,
                    disabled,
                    close_window_disabled,
                )
            }

            if self.show_leaf_collapse_buttons {
                self.tab_collapse(ui, path, tabbar_outer_rect, fade_style, collapsed)
            }

            (tabs_ui.min_rect().width(), tab_hovered)
        };

        self.tab_bar_scroll(
            ui,
            state,
            path,
            actual_width,
            available_width,
            scroll_bar_width,
            &tabbar_response,
            tab_hovered,
            fade_style,
        );

        tabbar_outer_rect
    }

    #[allow(clippy::too_many_arguments)]
    fn tabs(
        &mut self,
        tabs_ui: &mut Ui,
        state: &mut State,
        path: NodePath,
        tab_viewer: &mut impl TabViewer<Tab = Tab>,
        tabbar_outer_rect: Rect,
        tab_widths: &[f32],
        fade: Option<&Style>,
    ) -> bool {
        let mut tab_hovered = false;

        assert!(self.dock_state[path].is_leaf());

        let focused = self.dock_state.focused_leaf();
        let tabs_len = {
            let tabs = self.dock_state[path]
                .tabs()
                .expect("This node must be a leaf here");
            tabs.len()
        };

        for tab_index in 0..tabs_len {
            let id = self
                .id
                .with((path.surface, "surface"))
                .with((path.node, "node"))
                .with((tab_index, "tab"));
            let tab_index = TabIndex(tab_index);
            let is_being_dragged = tabs_ui.ctx().is_being_dragged(id)
                && tabs_ui.input(|i| i.pointer.is_decidedly_dragging())
                && self.draggable_tabs;

            if is_being_dragged {
                tabs_ui.output_mut(|o| o.cursor_icon = CursorIcon::Grabbing);
            }

            let exact_width = tab_widths.get(tab_index.0).copied();
            let (is_active, label, tab_style, closeable) = {
                let leaf = self.dock_state[path]
                    .get_leaf_mut()
                    .expect("This node must be a leaf");
                let style = fade.unwrap_or_else(|| self.style.as_ref().unwrap());
                let tab = &mut leaf.tabs[tab_index.0];
                let tab_style = tab_viewer.tab_style_override(tab, &style.tab);
                let closeable = tab_viewer.is_closeable(tab);
                let close_w = if self.show_close_buttons && closeable {
                    Style::TAB_CLOSE_BUTTON_SIZE.min(style.tab_bar.height)
                } else {
                    0.0
                };
                let label = exact_width
                    .and_then(|w| {
                        let max_text = (w - close_w - 2.0 * TAB_X_SPACING).at_least(4.0);
                        tab_viewer.fit_title(tab, tabs_ui, max_text)
                    })
                    .unwrap_or_else(|| tab_viewer.title(tab));
                (
                    leaf.active == tab_index || is_being_dragged,
                    label,
                    tab_style.unwrap_or(style.tab.clone()),
                    closeable,
                )
            };

            let show_close_button = self.show_close_buttons && closeable;

            let (response, title_id) = if is_being_dragged {
                let layer_id = LayerId::new(Order::Tooltip, id);
                let response = tabs_ui
                    .scope_builder(UiBuilder::new().layer_id(layer_id), |ui| {
                        self.tab_title(
                            ui,
                            &tab_style,
                            id,
                            label,
                            is_active && Some(path) == focused,
                            is_active,
                            is_being_dragged,
                            exact_width,
                            show_close_button,
                            fade,
                        )
                    })
                    .response;
                let title_id = response.id;

                let response =
                    tabs_ui.interact(response.rect, id.with("dragged"), Sense::click_and_drag());

                if let Some(delta) = self.try_initiate_tab_drag(tabs_ui, state, path, tab_index) {
                    tabs_ui
                        .ctx()
                        .transform_layer_shapes(layer_id, TSTransform::new(delta, 1.0));
                }

                (response, title_id)
            } else {
                if tab_index.0 != 0 {
                    tabs_ui.allocate_space(vec2(tab_style.spacing, 0.0));
                }
                let (mut response, close_response) = self.tab_title(
                    tabs_ui,
                    &tab_style,
                    id,
                    label,
                    is_active && Some(path) == focused,
                    is_active,
                    is_being_dragged,
                    exact_width,
                    show_close_button,
                    fade,
                );
                let title_id = response.id;
                let close_clicked = close_response.is_some_and(|res| res.clicked());
                let is_lonely_tab = self.dock_state[path.surface].num_tabs() == 1;

                if self.show_tab_name_on_hover {
                    let tabs = self.dock_state[path]
                        .tabs_mut()
                        .expect("This node must be a leaf");
                    let tab = &mut tabs[tab_index.0];
                    response = response.on_hover_ui(|ui| {
                        ui.label(tab_viewer.title(tab));
                    });
                }

                if self.tab_context_menus {
                    let eject_button =
                        Button::new(&self.dock_state.translations.tab_context_menu.eject_button);
                    let close_button =
                        Button::new(&self.dock_state.translations.tab_context_menu.close_button);
                    let hide_tab_bar_button = Button::new(
                        &self
                            .dock_state
                            .translations
                            .tab_context_menu
                            .hide_tab_bar_button,
                    );

                    response.context_menu(|ui| {
                        let leaf = self.dock_state[path]
                            .get_leaf_mut()
                            .expect("This node must be a leaf");
                        let tab = &mut leaf.tabs[tab_index.0];

                        tab_viewer.context_menu(ui, tab, path);
                        if (path.surface.is_main() || !is_lonely_tab)
                            && tab_viewer.allowed_in_windows(tab)
                            && ui.add(eject_button).clicked()
                        {
                            self.to_detach.push((path, tab_index).into());
                            ui.close();
                        }
                        if show_close_button && ui.add(close_button).clicked() {
                            match tab_viewer.on_close(tab) {
                                OnCloseResponse::Close => self.to_remove.push(TabRemoval::Tab(
                                    (path, tab_index).into(),
                                    ForcedRemoval(false),
                                )),
                                OnCloseResponse::Focus => {
                                    leaf.active = tab_index;
                                    self.new_focused = Some(path);
                                }
                                OnCloseResponse::Ignore => (),
                            }
                            ui.close();
                        }
                        if self.hidable_tab_bars && ui.add(hide_tab_bar_button).clicked() {
                            leaf.tab_bar_hidden = true;
                        }
                    });
                }

                if close_clicked {
                    self.to_remove.push(TabRemoval::Tab(
                        (path, tab_index).into(),
                        ForcedRemoval(false),
                    ));
                }

                if let Some(pos) = state.last_hover_pos {
                    // Use response.rect.contains instead of
                    // response.hovered as the dragged tab covers
                    // the underlying tab
                    if state.drag_start.is_some() && response.rect.contains(pos) {
                        self.tab_hover_rect = Some((response.rect, tab_index));
                    }
                }

                (response, title_id)
            };

            if response.hovered() {
                tab_hovered = true;
            }

            // Paint hline below each tab unless its active (or option says otherwise).
            let leaf = self.dock_state.leaf_mut(path).unwrap();
            let tab = &mut leaf.tabs[tab_index.0];
            let style = fade.unwrap_or_else(|| self.style.as_ref().unwrap());
            let tab_style = tab_viewer.tab_style_override(tab, &style.tab);
            let tab_style = tab_style.as_ref().unwrap_or(&style.tab);

            if !is_active || tab_style.hline_below_active_tab_name {
                let px = tabs_ui.ctx().pixels_per_point().recip();
                tabs_ui.painter().hline(
                    response.rect.x_range(),
                    if self.tab_bar_bottom {
                        tabbar_outer_rect.top() + px
                    } else {
                        tabbar_outer_rect.bottom() - px
                    },
                    (px, style.tab_bar.hline_color),
                );
            }

            if response.clicked()
                || (tabs_ui.memory(|m| m.has_focus(title_id))
                    && tabs_ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)))
            {
                leaf.active = tab_index;
                self.new_focused = Some(path);
            }

            tab_viewer.on_tab_button(tab, &response);

            if self.show_close_buttons && tab_viewer.is_closeable(tab) && response.middle_clicked()
            {
                self.to_remove.push(TabRemoval::Tab(
                    (path, tab_index).into(),
                    ForcedRemoval(false),
                ));
            }
        }

        tab_hovered
    }

    /// Draws the tab add button.
    #[allow(clippy::too_many_arguments)]
    fn tab_plus(
        &mut self,
        ui: &mut Ui,
        path: NodePath,
        tab_viewer: &mut impl TabViewer<Tab = Tab>,
        tabbar_outer_rect: Rect,
        offset: f32,
        fade_style: Option<&Style>,
    ) {
        let rect = Rect::from_min_max(
            tabbar_outer_rect.right_top() - vec2(Style::TAB_ADD_BUTTON_SIZE + offset, 0.0),
            tabbar_outer_rect.right_bottom() - vec2(offset, 2.0),
        );

        let ui = &mut ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center))
                .id_salt((path.node, "tab_add")),
        );

        let (rect, mut response) = ui.allocate_exact_size(ui.available_size(), Sense::click());

        response = response.on_hover_cursor(CursorIcon::PointingHand);

        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());
        let color = if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect, CornerRadius::ZERO, style.buttons.add_tab_bg_fill);
            style.buttons.add_tab_active_color
        } else {
            style.buttons.add_tab_color
        };

        let mut plus_rect = rect;

        rect_set_size_centered(&mut plus_rect, Vec2::splat(Style::TAB_ADD_PLUS_SIZE));

        ui.painter().line_segment(
            [plus_rect.center_top(), plus_rect.center_bottom()],
            Stroke::new(1.0_f32, color),
        );
        ui.painter().line_segment(
            [plus_rect.right_center(), plus_rect.left_center()],
            Stroke::new(1.0_f32, color),
        );

        // Draw button left border.
        ui.painter().vline(
            rect.left(),
            rect.y_range(),
            Stroke::new(
                ui.ctx().pixels_per_point().recip(),
                style.buttons.add_tab_border_color,
            ),
        );

        let popup_id = ui.id().with("tab_add_popup");
        if self.show_add_popup {
            Popup::from_toggle_button_response(&response)
                .id(popup_id)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    tab_viewer.add_popup(ui, path);
                });
        }

        if response.clicked() {
            tab_viewer.on_add(path);
        }
    }

    /// Draws the close all button.
    #[allow(clippy::too_many_arguments)]
    #[allow(unused_assignments)]
    fn tab_close_all(
        &mut self,
        ui: &mut Ui,
        path: NodePath,
        tabbar_outer_rect: Rect,
        fade_style: Option<&Style>,
        disabled: bool,
        close_window_disabled: bool,
    ) {
        let rect = Rect::from_min_max(
            tabbar_outer_rect.right_top() - vec2(Style::TAB_CLOSE_ALL_BUTTON_SIZE, 0.0),
            tabbar_outer_rect.right_bottom() - vec2(0.0, 2.0),
        );

        let ui = &mut ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center))
                .id_salt((path.node, "tab_close_all")),
        );

        let (rect, mut response) = ui.allocate_exact_size(ui.available_size(), Sense::click());

        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());

        // Whether we're on "secondary button mode" due to modifier keys
        let on_secondary_button = self.is_on_secondary_button(path.surface, ui, &response);

        let mut stroke_color = if disabled {
            style.buttons.close_all_tabs_disabled_color
        } else if response.hovered() || response.has_focus() {
            if !(close_window_disabled && on_secondary_button) {
                ui.painter().rect_filled(
                    rect,
                    CornerRadius::ZERO,
                    style.buttons.close_all_tabs_bg_fill,
                );
            }
            style.buttons.close_all_tabs_active_color
        } else {
            style.buttons.close_all_tabs_color
        };

        let mut close_all_rect = rect;

        rect_set_size_centered(&mut close_all_rect, Vec2::splat(Style::TAB_CLOSE_ALL_SIZE));

        if !disabled {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }

        if on_secondary_button {
            // Close the entire window
            if close_window_disabled {
                stroke_color = style.buttons.close_all_tabs_disabled_color;
                response = response
                    .on_hover_cursor(CursorIcon::NotAllowed)
                    .on_hover_text(
                        self.dock_state
                            .translations
                            .leaf
                            .close_all_button_disabled_tooltip
                            .as_str(),
                    );
            }
            Self::draw_close_window_symbol(ui, stroke_color, close_all_rect);
        } else {
            // Close all tabs in this leaf
            if !disabled {
                if !path.surface.is_main() && self.secondary_button_context_menu {
                    response.context_menu(|ui| {
                        ui.add_enabled_ui(!close_window_disabled, |ui| {
                            if ui
                                .button(&self.dock_state.translations.leaf.close_all_button)
                                .on_disabled_hover_text(
                                    self.dock_state
                                        .translations
                                        .leaf
                                        .close_all_button_disabled_tooltip
                                        .as_str(),
                                )
                                .clicked()
                            {
                                self.to_remove.push(TabRemoval::Window(path.surface));
                            }
                        });
                    });
                }
            } else {
                response = response
                    .on_hover_cursor(CursorIcon::NotAllowed)
                    .on_hover_text(
                        self.dock_state
                            .translations
                            .leaf
                            .close_button_disabled_tooltip
                            .as_str(),
                    );
            }

            if response.clicked() {
                if on_secondary_button {
                    if !close_window_disabled {
                        self.to_remove.push(TabRemoval::Window(path.surface));
                    }
                } else if !disabled {
                    self.to_remove.push(TabRemoval::Node(path));
                }
            }

            ui.painter().line_segment(
                [close_all_rect.left_top(), close_all_rect.right_bottom()],
                Stroke::new(1.0_f32, stroke_color),
            );
            ui.painter().line_segment(
                [close_all_rect.right_top(), close_all_rect.left_bottom()],
                Stroke::new(1.0_f32, stroke_color),
            );
        }

        // Draw button left border.
        ui.painter().vline(
            rect.left(),
            rect.y_range(),
            Stroke::new(
                ui.ctx().pixels_per_point().recip(),
                style.buttons.close_all_tabs_border_color,
            ),
        );

        if !disabled && !on_secondary_button {
            response = self.show_tooltip_hints(path.surface, response);
        }
    }

    /// Draws the collapse button.
    fn tab_collapse(
        &mut self,
        ui: &mut Ui,
        path: NodePath,
        tabbar_outer_rect: Rect,
        fade_style: Option<&Style>,
        collapsed: bool,
    ) {
        let rect = Rect::from_min_max(
            tabbar_outer_rect.left_top(),
            tabbar_outer_rect.left_bottom() + vec2(Style::TAB_COLLAPSE_BUTTON_SIZE, 0.0),
        );

        let ui = &mut ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center))
                .id_salt((path.node, "tab_collapse")),
        );

        let (rect, mut response) = ui.allocate_exact_size(ui.available_size(), Sense::click());

        response = response.on_hover_cursor(CursorIcon::PointingHand);

        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());

        // Whether we're on "secondary button mode" due to modifier keys
        let on_secondary_button = self.is_on_secondary_button(path.surface, ui, &response);

        let color = if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(
                rect,
                CornerRadius::ZERO,
                style.buttons.collapse_tabs_bg_fill,
            );
            style.buttons.collapse_tabs_active_color
        } else {
            style.buttons.collapse_tabs_color
        };

        let mut arrow_rect = rect;
        rect_set_size_centered(&mut arrow_rect, Vec2::splat(Style::TAB_COLLAPSE_ARROW_SIZE));

        if on_secondary_button {
            // Collapse the entire window
            Self::draw_chevron_down(ui, style, color, arrow_rect);
        } else {
            // Draw arrow.
            Self::draw_arrow(collapsed, ui, color, arrow_rect);
        }

        // Draw button right border.
        ui.painter().vline(
            rect.right(),
            rect.y_range(),
            Stroke::new(
                ui.ctx().pixels_per_point().recip(),
                style.buttons.collapse_tabs_border_color,
            ),
        );

        if response.clicked() {
            if on_secondary_button {
                self.window_toggle_minimized(path.surface);
            } else {
                self.dock_state[path].set_collapsed(!collapsed);
                self.dock_state[path.surface].node_update_collapsed(path.node);
                self.window_update_collapsed(path);
            }
        }

        if !path.surface.is_main() && self.secondary_button_context_menu {
            response.context_menu(|ui| {
                if ui
                    .button(&self.dock_state.translations.leaf.minimize_button)
                    .clicked()
                {
                    ui.close();
                    self.window_toggle_minimized(path.surface);
                }
            });
        }

        if !on_secondary_button {
            self.show_tooltip_hints(path.surface, response);
        }
    }

    fn show_tooltip_hints(&mut self, surface_index: SurfaceIndex, response: Response) -> Response {
        if !surface_index.is_main()
            && self.show_secondary_button_hint
            && (self.secondary_button_context_menu || self.secondary_button_on_modifier)
        {
            let hint = if self.secondary_button_context_menu && self.secondary_button_on_modifier {
                &self
                    .dock_state
                    .translations
                    .leaf
                    .minimize_button_modifier_menu_hint
            } else if self.secondary_button_context_menu {
                &self.dock_state.translations.leaf.minimize_button_menu_hint
            } else {
                &self
                    .dock_state
                    .translations
                    .leaf
                    .minimize_button_modifier_hint
            };
            return response.on_hover_text(hint);
        }
        response
    }

    fn is_on_secondary_button(
        &self,
        surface_index: SurfaceIndex,
        ui: &mut Ui,
        response: &Response,
    ) -> bool {
        !surface_index.is_main()
            && self.secondary_button_on_modifier
            && ui.input(|i| {
                i.modifiers
                    .matches_logically(self.secondary_button_modifiers)
            })
            && (response.hovered() || response.has_focus() || response.is_pointer_button_down_on())
    }

    fn draw_close_window_symbol(ui: &mut Ui, stroke_color: Color32, close_all_rect: Rect) {
        ui.painter().add(Shape::line(
            vec![
                close_all_rect
                    .right_center()
                    .lerp(close_all_rect.right_bottom(), 0.5),
                close_all_rect.right_bottom(),
                close_all_rect.left_bottom(),
                close_all_rect.left_top(),
                close_all_rect
                    .center_top()
                    .lerp(close_all_rect.left_top(), 0.5),
            ],
            Stroke::new(1.0_f32, stroke_color),
        ));
        ui.painter().line_segment(
            [close_all_rect.center_top(), close_all_rect.right_center()],
            Stroke::new(1.0_f32, stroke_color),
        );
        ui.painter().line_segment(
            [close_all_rect.center(), close_all_rect.right_top()],
            Stroke::new(1.0_f32, stroke_color),
        );
    }

    /// Checks if a drag has exceeded the movement threshold, and if so,
    /// stores DragData for the given tab. Returns the drag delta if stored.
    fn try_initiate_tab_drag(
        &self,
        ui: &Ui,
        state: &mut State,
        path: NodePath,
        tab_index: TabIndex,
    ) -> Option<Vec2> {
        let pointer_pos = ui.ctx().pointer_interact_pos()?;
        let start = *state.drag_start.get_or_insert(pointer_pos);
        let delta = pointer_pos - start;
        (delta.x.abs() > 30.0 || delta.y.abs() > 6.0).then(|| {
            ui.memory_mut(|mem| {
                mem.data.insert_temp(
                    self.id.with("drag_data"),
                    Some(DragData {
                        src: TreeComponent::Tab((path, tab_index).into()),
                        rect: self.dock_state[path].rect().unwrap(),
                    }),
                );
            });
            delta
        })
    }

    fn draw_arrow(collapsed: bool, ui: &mut Ui, color: Color32, arrow_rect: Rect) {
        ui.painter().add(Shape::convex_polygon(
            if collapsed {
                // Arrow pointing rightwards.
                vec![
                    arrow_rect.left_top(),
                    arrow_rect.right_center(),
                    arrow_rect.left_bottom(),
                ]
            } else {
                // Arrow pointing downwards.
                vec![
                    arrow_rect.left_top(),
                    arrow_rect.right_top(),
                    arrow_rect.center_bottom(),
                ]
            },
            color,
            Stroke::NONE,
        ));
    }

    fn draw_chevron_down(ui: &mut Ui, style: &Style, color: Color32, arrow_rect: Rect) {
        ui.painter().add(Shape::convex_polygon(
            // Arrow pointing downwards.
            vec![
                arrow_rect.left_top(),
                arrow_rect.right_top(),
                arrow_rect.center(),
            ],
            color,
            Stroke::NONE,
        ));

        // Chevron pointing downwards.
        ui.painter().add(Shape::convex_polygon(
            vec![
                arrow_rect.left_center(),
                arrow_rect.right_center(),
                arrow_rect.center_bottom(),
            ],
            color,
            Stroke::NONE,
        ));
        let color = style.buttons.minimize_window_bg_fill;
        ui.painter().add(Shape::convex_polygon(
            vec![
                arrow_rect
                    .left_center()
                    .lerp(arrow_rect.right_center(), 0.25),
                arrow_rect
                    .left_center()
                    .lerp(arrow_rect.right_center(), 0.75),
                arrow_rect.center().lerp(arrow_rect.center_bottom(), 0.5),
            ],
            color,
            Stroke::NONE,
        ));
    }

    /// Updates the collapsed state of the node and its parents.
    fn window_update_collapsed(&mut self, path: NodePath) {
        let surface = &mut self.dock_state[path.surface];
        let collapsed = surface[path.node].is_collapsed();
        if !collapsed {
            if let Some(window_state) = self.dock_state.get_window_state_mut(path.surface) {
                window_state.set_new(true);
            }
        } else if surface.root_node().is_some_and(|root| root.is_collapsed()) {
            let root_index = NodeIndex::root();
            let surface_height = if surface.root_node().is_some() {
                surface[root_index].rect().unwrap().height()
            } else {
                0.0
            };
            if let Some(window_state) = self.dock_state.get_window_state_mut(path.surface) {
                window_state.set_expanded_height(surface_height);
            }
        }
    }

    /// [AsOne] Photoshop-style `»` overflow button at the right end of an overflowing tab bar,
    /// opening a scrollable list of all tabs in the leaf.
    fn tab_overflow_menu(
        &mut self,
        ui: &mut Ui,
        path: NodePath,
        tab_viewer: &mut impl TabViewer<Tab = Tab>,
        tabbar_outer_rect: Rect,
        offset: f32,
        fade_style: Option<&Style>,
    ) {
        let rect = Rect::from_min_max(
            tabbar_outer_rect.right_top() - vec2(Style::TAB_OVERFLOW_BUTTON_SIZE + offset, 0.0),
            tabbar_outer_rect.right_bottom() - vec2(offset, 0.0),
        );

        let ui = &mut ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center))
                .id_salt((path.node, "tab_overflow")),
        );

        let (rect, mut response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        response = response.on_hover_cursor(CursorIcon::PointingHand);

        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());
        let px = ui.ctx().pixels_per_point().recip();
        let active = response.hovered() || response.has_focus();
        let bg = if active {
            style.buttons.add_tab_bg_fill
        } else {
            style.tab_bar.bg_fill
        };
        let color = if active {
            style.buttons.add_tab_active_color
        } else {
            style.buttons.add_tab_color
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
        ui.painter().vline(
            rect.left(),
            rect.y_range(),
            Stroke::new(px, style.tab_bar.hline_color),
        );
        ui.painter().vline(
            rect.right() - px * 0.5,
            rect.y_range(),
            Stroke::new(px, style.tab_bar.hline_color),
        );
        ui.painter().hline(
            rect.x_range(),
            if self.tab_bar_bottom {
                rect.top() + px
            } else {
                rect.bottom() - px
            },
            (px, style.tab_bar.hline_color),
        );

        // Double chevron `»`.
        let c = rect.center();
        let (dx, dy) = (3.0, 4.0);
        for shift in [-2.5_f32, 2.5_f32] {
            let x = c.x + shift;
            ui.painter().line_segment(
                [pos2(x - dx * 0.5, c.y - dy), pos2(x + dx * 0.5, c.y)],
                Stroke::new(1.4, color),
            );
            ui.painter().line_segment(
                [pos2(x + dx * 0.5, c.y), pos2(x - dx * 0.5, c.y + dy)],
                Stroke::new(1.4, color),
            );
        }

        let just_clicked = response.clicked();
        let popup_id = ui.id().with("tab_overflow_popup");
        Popup::from_toggle_button_response(&response)
            .id(popup_id)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    ui.set_min_width(180.0);
                    let leaf = self.dock_state[path]
                        .get_leaf_mut()
                        .expect("This node must be a leaf");
                    let active_idx = leaf.active;
                    for i in 0..leaf.tabs.len() {
                        let is_active = active_idx.0 == i;
                        let title = tab_viewer.popup_title(&mut leaf.tabs[i]);
                        let item = ui.selectable_label(is_active, title);
                        if is_active && just_clicked {
                            item.scroll_to_me(Some(Align::Center));
                        }
                        if item.clicked() {
                            leaf.active = TabIndex(i);
                            self.new_focused = Some(path);
                            ui.close();
                        }
                    }
                });
            });

        if let Some(tip) = tab_viewer.overflow_button_tooltip() {
            let _ = response.on_hover_text(tip);
        }
    }

    /// * `active` means "the tab that is opened in the parent panel".
    /// * `focused` means "the tab that was last interacted with".
    ///
    /// Returns the main button response plus the response of the close button, if any.
    #[allow(clippy::too_many_arguments)]
    fn tab_title(
        &mut self,
        ui: &mut Ui,
        tab_style: &TabStyle,
        id: Id,
        label: WidgetText,
        focused: bool,
        active: bool,
        is_being_dragged: bool,
        exact_width: Option<f32>,
        show_close_button: bool,
        fade: Option<&Style>,
    ) -> (Response, Option<Response>) {
        let style = fade.unwrap_or_else(|| self.style.as_ref().unwrap());
        let x_spacing = TAB_X_SPACING;
        let close_button_size = if show_close_button {
            Style::TAB_CLOSE_BUTTON_SIZE.min(style.tab_bar.height)
        } else {
            0.0
        };
        let (galley, tab_width) = match exact_width {
            Some(w) => {
                let max_text = (w - close_button_size - 2.0 * x_spacing).at_least(4.0);
                let galley = label.into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    max_text,
                    TextStyle::Button,
                );
                (galley, w)
            }
            None => {
                let galley = label.into_galley(ui, None, f32::INFINITY, TextStyle::Button);
                let text_width = galley.size().x + 2.0 * x_spacing;
                let minimum_width = tab_style
                    .minimum_width
                    .unwrap_or(0.0)
                    .at_least(text_width + close_button_size);
                (galley, minimum_width)
            }
        };

        let (_, tab_rect) = ui.allocate_space(vec2(tab_width, ui.available_height()));
        let mut response = ui.interact(tab_rect, id, Sense::click_and_drag());
        if ui.ctx().dragged_id().is_none() && self.draggable_tabs {
            response = response.on_hover_cursor(CursorIcon::Grab);
        }

        let tab_style = if focused || is_being_dragged {
            if response.has_focus() {
                &tab_style.focused_with_kb_focus
            } else {
                &tab_style.focused
            }
        } else if active {
            if response.has_focus() {
                &tab_style.active_with_kb_focus
            } else {
                &tab_style.active
            }
        } else if response.hovered() {
            &tab_style.hovered
        } else if response.has_focus() {
            &tab_style.inactive_with_kb_focus
        } else {
            &tab_style.inactive
        };

        // [AsOne] Tab bar below the body: round the bottom corners instead of the top ones.
        let flipped;
        let tab_style = if self.tab_bar_bottom {
            let r = tab_style.corner_radius;
            flipped = crate::TabInteractionStyle {
                corner_radius: egui::CornerRadius { nw: r.sw, ne: r.se, sw: r.nw, se: r.ne },
                ..tab_style.clone()
            };
            &flipped
        } else {
            tab_style
        };

        // Draw the full tab first and then the stroke on top to avoid the stroke
        // mixing with the background color.
        ui.painter()
            .rect_filled(tab_rect, tab_style.corner_radius, tab_style.bg_fill);
        let stroke_rect = rect_stroke_box(tab_rect, 1.0);
        ui.painter().rect_stroke(
            stroke_rect,
            tab_style.corner_radius,
            Stroke::new(1.0_f32, tab_style.outline_color),
            StrokeKind::Inside,
        );
        if !is_being_dragged {
            // Make the tab name area connect with the tab ui area.
            let (x_range, y) = if self.tab_bar_bottom {
                (
                    RangeInclusive::new(
                        stroke_rect.min.x + f32::max(tab_style.corner_radius.nw.into(), 1.5),
                        stroke_rect.max.x - f32::max(tab_style.corner_radius.ne.into(), 1.5),
                    ),
                    stroke_rect.top(),
                )
            } else {
                (
                    RangeInclusive::new(
                        stroke_rect.min.x + f32::max(tab_style.corner_radius.sw.into(), 1.5),
                        stroke_rect.max.x - f32::max(tab_style.corner_radius.se.into(), 1.5),
                    ),
                    stroke_rect.bottom(),
                )
            };
            ui.painter()
                .hline(x_range, y, Stroke::new(2.0_f32, tab_style.bg_fill));
        }

        let mut text_rect = tab_rect;
        text_rect.set_width(text_rect.width() - close_button_size);
        let text_pos = {
            let pos = Align2::CENTER_CENTER.pos_in_rect(&text_rect.shrink2(vec2(x_spacing, 0.0)));
            pos - galley.size() / 2.0
        };

        ui.painter()
            .add(TextShape::new(text_pos, galley, tab_style.text_color));

        let close_response = show_close_button.then(|| {
            let mut close_button_rect = tab_rect;
            close_button_rect.set_left(text_rect.right());
            close_button_rect =
                Rect::from_center_size(close_button_rect.center(), Vec2::splat(close_button_size));

            let close_response = ui
                .interact(close_button_rect, id.with("close-button"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);

            let color = if close_response.hovered() || close_response.has_focus() {
                style.buttons.close_tab_active_color
            } else {
                style.buttons.close_tab_color
            };

            if close_response.hovered() || close_response.has_focus() {
                let mut corner_radius = tab_style.corner_radius;
                corner_radius.nw = 0;
                corner_radius.sw = 0;

                ui.painter().rect_filled(
                    close_button_rect,
                    corner_radius,
                    style.buttons.close_tab_bg_fill,
                );
            }

            let mut x_rect = close_button_rect;
            rect_set_size_centered(&mut x_rect, Vec2::splat(Style::TAB_CLOSE_X_SIZE));
            ui.painter().line_segment(
                [x_rect.left_top(), x_rect.right_bottom()],
                Stroke::new(1.0_f32, color),
            );
            ui.painter().line_segment(
                [x_rect.right_top(), x_rect.left_bottom()],
                Stroke::new(1.0_f32, color),
            );

            close_response
        });

        (response, close_response)
    }

    #[allow(clippy::too_many_arguments)]
    fn tab_bar_scroll(
        &mut self,
        ui: &mut Ui,
        state: &State,
        path: NodePath,
        actual_width: f32,
        available_width: f32,
        scroll_bar_width: f32,
        tabbar_response: &Response,
        tab_hovered: bool,
        fade_style: Option<&Style>,
    ) {
        if available_width <= 0.0 {
            return;
        }

        let leaf = self.dock_state[path]
            .get_leaf_mut()
            .expect("This node must be a leaf");
        let overflow = (actual_width - available_width).at_least(0.0);
        let style = fade_style.unwrap_or_else(|| self.style.as_ref().unwrap());

        // Compare to 1.0 and not 0.0 to avoid drawing a scroll bar due
        // to floating point precision issue during tab drawing.
        if overflow > 1.0 {
            if style.tab_bar.show_scroll_bar_on_overflow {
                // [AsOne] High-contrast scrollbar with 1px dark/light outline and track click-to-jump.
                let bar_height = 9.0;
                let (scroll_bar_rect, scroll_bar_response) = ui.allocate_exact_size(
                    vec2(scroll_bar_width, bar_height),
                    Sense::click(),
                );

                // Compute scroll bar handle position and size (min 28px so it never disappears).
                let overflow_ratio = actual_width / available_width;
                let scroll_ratio = (-leaf.scroll / overflow).clamp(0.0, 1.0);

                let scroll_bar_handle_size = (overflow_ratio.recip() * scroll_bar_rect.width())
                    .clamp(28.0_f32.min(scroll_bar_rect.width()), scroll_bar_rect.width());
                let scroll_bar_handle_start = lerp(
                    scroll_bar_rect.left()..=scroll_bar_rect.right() - scroll_bar_handle_size,
                    scroll_ratio,
                );
                let scroll_bar_handle_rect = Rect::from_min_size(
                    pos2(scroll_bar_handle_start, scroll_bar_rect.min.y + 1.0),
                    vec2(scroll_bar_handle_size, (bar_height - 2.0).at_least(4.0)),
                );

                let scroll_bar_handle_response = ui
                    .interact(
                        scroll_bar_handle_rect,
                        self.id.with((path.node, "node")),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(CursorIcon::Grab);

                let travel = (scroll_bar_rect.width() - scroll_bar_handle_size).at_least(0.0);
                if travel > 0.0 {
                    let points_to_scroll_coefficient = overflow / travel;
                    if scroll_bar_handle_response.dragged() {
                        ui.output_mut(|o| o.cursor_icon = CursorIcon::Grabbing);
                        leaf.scroll -=
                            scroll_bar_handle_response.drag_delta().x * points_to_scroll_coefficient;
                    } else if scroll_bar_response.clicked()
                        && let Some(pos) = scroll_bar_response.interact_pointer_pos()
                        && !scroll_bar_handle_rect.contains(pos)
                    {
                        let target_ratio = ((pos.x
                            - scroll_bar_rect.left()
                            - scroll_bar_handle_size * 0.5)
                            / travel)
                            .clamp(0.0, 1.0);
                        leaf.scroll = -target_ratio * overflow;
                    }

                    if let Some(pos) = state.last_hover_pos
                        && scroll_bar_rect.contains(pos)
                    {
                        leaf.scroll += ui.input(|i| i.smooth_scroll_delta.y + i.smooth_scroll_delta.x)
                            * points_to_scroll_coefficient;
                    }
                }

                // Draw track, bottom line, handle fill, and high-contrast 1px handle outline.
                ui.painter()
                    .rect_filled(scroll_bar_rect, 0.0, style.tab_bar.scroll_bar_bg_fill);
                let px = ui.ctx().pixels_per_point().recip();
                ui.painter().hline(
                    scroll_bar_rect.x_range(),
                    scroll_bar_rect.bottom() - px * 0.5,
                    (px, style.tab_bar.hline_color),
                );

                let handle_active =
                    scroll_bar_handle_response.hovered() || scroll_bar_handle_response.dragged();
                let handle_fill = if handle_active {
                    style.tab_bar.scroll_bar_handle_active_fill
                } else {
                    style.tab_bar.scroll_bar_handle_fill
                };
                let radius = scroll_bar_handle_rect.height() * 0.5;
                ui.painter()
                    .rect_filled(scroll_bar_handle_rect, radius, handle_fill);
                if style.tab_bar.scroll_bar_handle_stroke.width > 0.0 {
                    ui.painter().rect_stroke(
                        scroll_bar_handle_rect,
                        radius,
                        style.tab_bar.scroll_bar_handle_stroke,
                        StrokeKind::Inside,
                    );
                }
            }

            // Handle user input.
            if tabbar_response.hovered() || tab_hovered {
                leaf.scroll += ui.input(|i| i.smooth_scroll_delta.y + i.smooth_scroll_delta.x);
            }
        }

        leaf.scroll = leaf.scroll.clamp(-overflow, 0.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn tab_body(
        &mut self,
        ui: &mut Ui,
        state: &State,
        path: NodePath,
        tab_viewer: &mut impl TabViewer<Tab = Tab>,
        spacing: Vec2,
        tabbar_rect: Rect,
        fade: Option<(&Style, f32)>,
        collapsed: bool,
    ) {
        let (body_rect, _body_response) =
            ui.allocate_exact_size(ui.available_size_before_wrap(), Sense::hover());

        let leaf = self
            .dock_state
            .leaf_mut(path)
            .expect("This node must be a leaf");
        let LeafNode {
            rect,
            viewport,
            tabs,
            active,
            ..
        } = leaf;
        if !collapsed && let Some(tab) = tabs.get_mut(active.0) {
            if *viewport != body_rect {
                *viewport = body_rect;
                tab_viewer.on_rect_changed(tab);
            }

            if ui.input(|i| i.pointer.any_click())
                && let Some(pos) = state.last_hover_pos
                && body_rect.contains(pos)
                && !tabbar_rect.contains(pos)
                && Some(ui.layer_id()) == ui.ctx().layer_id_at(pos)
            {
                self.new_focused = Some(path);
            }

            let (style, fade_factor) = fade.unwrap_or_else(|| (self.style.as_ref().unwrap(), 1.0));
            let tabs_styles = tab_viewer.tab_style_override(tab, &style.tab);

            let tabs_style = tabs_styles.as_ref().unwrap_or(&style.tab);

            if tab_viewer.clear_background(tab) {
                ui.painter().rect_filled(
                    body_rect,
                    tabs_style.tab_body.corner_radius,
                    tabs_style.tab_body.bg_fill,
                );
            }

            // Construct a new ui with the correct tab id.
            //
            // We are forced to use `Ui::new` because other methods (eg: push_id) always mix
            // the provided id with their own which would cause tabs to change id when moved
            // from node to node.
            let id = tab_body_id(self.id, path, tab_viewer.id(tab));
            ui.ctx().check_for_id_clash(id, body_rect, "a tab with id");
            let ui = &mut Ui::new(
                ui.ctx().clone(),
                id,
                UiBuilder::new().max_rect(body_rect).layer_id(ui.layer_id()),
            );
            ui.set_clip_rect(Rect::from_min_max(ui.cursor().min, ui.clip_rect().max));

            // Use initial spacing for ui.
            ui.spacing_mut().item_spacing = spacing;

            // Offset the background rectangle up to hide the top border behind the clip rect.
            // To avoid anti-aliasing lines when the stroke width is not divisible by two, we
            // need to calculate the effective anti-aliased stroke width.
            let effective_stroke_width = (tabs_style.tab_body.stroke.width / 2.0).ceil() * 2.0;
            let tab_body_rect = if self.tab_bar_bottom {
                Rect::from_min_max(
                    ui.clip_rect().min,
                    ui.clip_rect().max + vec2(0.0, effective_stroke_width),
                )
            } else {
                Rect::from_min_max(
                    ui.clip_rect().min - vec2(0.0, effective_stroke_width),
                    ui.clip_rect().max,
                )
            };
            ui.painter().rect_stroke(
                rect_stroke_box(tab_body_rect, tabs_style.tab_body.stroke.width),
                tabs_style.tab_body.corner_radius,
                tabs_style.tab_body.stroke,
                StrokeKind::Inside,
            );

            ScrollArea::new(tab_viewer.scroll_bars(tab)).show(ui, |ui| {
                Frame::new()
                    .inner_margin(tabs_style.tab_body.inner_margin)
                    .show(ui, |ui| {
                        if fade_factor != 1.0 {
                            fade_visuals(ui.visuals_mut(), fade_factor);
                        }
                        let available_rect = ui.available_rect_before_wrap();
                        ui.expand_to_include_rect(available_rect);
                        tab_viewer.ui(ui, tab);
                    });
            });
        }

        // change hover destination
        if let Some(pointer) = state.last_hover_pos {
            // Prevent borrow checker issues.
            let rect = rect.to_owned();

            // if the dragged tab isn't allowed in a window,
            // it's unnecessary to change the hover state
            let is_dragged_valid = match &state.dnd {
                Some(DragDropState {
                    drag: DragData { src, .. },
                    ..
                }) => match *src {
                    TreeComponent::Tab(src_path) => {
                        if let Node::Leaf(leaf) =
                            &mut self.dock_state[src_path.surface][src_path.node]
                        {
                            tab_viewer.allowed_in_windows(&mut leaf.tabs[src_path.tab.0])
                                || path.surface == SurfaceIndex::main()
                        } else {
                            true
                        }
                    }
                    _ => unreachable!("collections of nodes can't be dragged (yet)"),
                },
                _ => true,
            };

            // Use rect.contains instead of response.hovered as the dragged tab covers
            // the underlying responses.
            if state.drag_start.is_some() && rect.contains(pointer) && is_dragged_valid {
                let on_title_bar = tabbar_rect.contains(pointer);
                let (dst, tab) = {
                    match self.tab_hover_rect {
                        Some((rect, tab_index)) => {
                            (TreeComponent::Tab((path, tab_index).into()), Some(rect))
                        }
                        None => (
                            TreeComponent::Node(path),
                            on_title_bar.then_some(tabbar_rect),
                        ),
                    }
                };

                ui.memory_mut(|mem| {
                    mem.data.insert_temp(
                        self.id.with("hover_data"),
                        Some(HoverData { rect, dst, tab }),
                    );
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{solve_tab_widths, tab_body_id};
    use crate::{NodeIndex, NodePath, SurfaceIndex};
    use egui::Id;

    #[test]
    fn elastic_tabs_shrink_before_overflowing() {
        let bounds = Some((100.0, 200.0));
        // 3 tabs of natural 250px in 650px bar -> capped at 200px each, no overflow.
        let (w, over) = solve_tab_widths(650.0, 0.0, &[(250.0, bounds); 3]);
        assert!(!over);
        assert_eq!(w, vec![200.0, 200.0, 200.0]);

        // 5 tabs of natural 250px in 650px bar -> shrink to ~130px each (>= 100px), still no overflow!
        let (w, over) = solve_tab_widths(650.0, 0.0, &[(250.0, bounds); 5]);
        assert!(!over);
        let sum: f32 = w.iter().sum();
        assert!((sum - 650.0).abs() < 1.0, "sum={sum}");
        assert!(w.iter().all(|&x| (129.0..=131.0).contains(&x)));

        // Short tab (#1 · a.jpg = 70px) is never padded wider, leaving more room for long tabs.
        let (w, over) = solve_tab_widths(370.0, 0.0, &[(70.0, bounds), (250.0, bounds), (250.0, bounds)]);
        assert!(!over);
        assert_eq!(w[0], 70.0);
        assert!((w[1] - 150.0).abs() < 1.0);

        // 8 tabs in 650px -> 8 * 100 = 800 > 650 -> stops at min 100px and signals overflow.
        let (w, over) = solve_tab_widths(650.0, 0.0, &[(250.0, bounds); 8]);
        assert!(over);
        assert_eq!(w, vec![100.0; 8]);
    }

    #[test]
    fn tab_body_ids_differ_between_surfaces() {
        let dock_area_id = Id::new("dock-area");
        let tab_id = Id::new("same-tab");
        let node = NodeIndex::root();

        let main = NodePath {
            surface: SurfaceIndex::main(),
            node,
        };
        let detached = NodePath {
            surface: SurfaceIndex(1),
            node,
        };

        assert_ne!(
            tab_body_id(dock_area_id, main, tab_id),
            tab_body_id(dock_area_id, detached, tab_id)
        );
    }
}
