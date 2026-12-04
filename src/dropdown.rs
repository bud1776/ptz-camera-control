//! A drop-down list that opens as soon as the mouse button goes down on it. Keep holding,
//! move to an option and let go to pick it (one gesture). A normal click opens it too, and a
//! second click on an option picks it. Esc, or clicking elsewhere, closes it.

use eframe::egui::{self, Align, Align2, Area, Color32, FontId, Frame, Order, Rect, Sense, Ui, Vec2};

#[derive(Clone, Copy, Default)]
struct State {
    open: bool,
    /// The press that opened it is still held.
    opening_press: bool,
    scrolled: bool,
}

const ROW_H: f32 = 22.0;
const MAX_LIST_H: f32 = 320.0;

pub fn dropdown<T: Clone + PartialEq>(
    ui: &mut Ui,
    id_salt: &str,
    width: f32,
    selected_text: &str,
    options: &[(T, String)],
    current: Option<&T>,
) -> Option<T> {
    let id = ui.make_persistent_id(("dropdown", id_salt));
    let enabled = ui.is_enabled();
    let h = ui.spacing().interact_size.y.max(24.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let mut st: State = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    if !enabled {
        st.open = false;
    }
    // Check pictures only: PTZ_SAMPLE_OPEN=<id> starts with that list open.
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static DONE: AtomicBool = AtomicBool::new(false);
        if std::env::var("PTZ_SAMPLE_OPEN").ok().as_deref() == Some(id_salt) && !DONE.swap(true, Ordering::SeqCst) {
            st.open = true;
        }
    }
    let ctx = ui.ctx().clone();
    let (pressed, released, pos, esc) = ctx.input(|i| {
        (
            i.pointer.any_pressed(),
            i.pointer.any_released(),
            i.pointer.interact_pos().or(i.pointer.hover_pos()),
            i.key_pressed(egui::Key::Escape),
        )
    });

    // contains_pointer() is false when a window (e.g. App Settings) is on top of the box, so
    // pressing on that window – to drag it – doesn't open a list hidden underneath.
    let press_on_button = enabled && pressed && pos.is_some_and(|p| rect.contains(p)) && resp.contains_pointer();
    if press_on_button {
        if st.open {
            st.open = false;
        } else {
            st.open = true;
            st.opening_press = true;
            st.scrolled = false;
        }
    }

    // The box itself.
    let visuals = if !enabled {
        ui.visuals().widgets.noninteractive
    } else if st.open || resp.is_pointer_button_down_on() {
        ui.visuals().widgets.active
    } else if resp.hovered() {
        ui.visuals().widgets.hovered
    } else {
        ui.visuals().widgets.inactive
    };
    let font = FontId::proportional(14.0);
    let text_col = if enabled { Color32::WHITE } else { Color32::from_gray(0x8a) };
    let p = ui.painter();
    p.rect_filled(rect, 3.0, visuals.weak_bg_fill);
    let text_rect = Rect::from_min_max(rect.min + Vec2::new(8.0, 0.0), rect.max - Vec2::new(22.0, 0.0));
    p.with_clip_rect(text_rect.intersect(ui.clip_rect())).text(
        text_rect.left_center(),
        Align2::LEFT_CENTER,
        selected_text,
        font.clone(),
        text_col,
    );
    let c = egui::pos2(rect.right() - 12.0, rect.center().y);
    p.add(egui::Shape::convex_polygon(
        vec![c + Vec2::new(-5.0, -3.0), c + Vec2::new(5.0, -3.0), c + Vec2::new(0.0, 3.0)],
        text_col,
        egui::Stroke::NONE,
    ));

    let mut chosen = None;
    if st.open {
        let longest = options
            .iter()
            .map(|(_, l)| ctx.fonts(|f| f.layout_no_wrap(l.clone(), font.clone(), Color32::WHITE).size().x))
            .fold(0.0_f32, f32::max);
        let scrolls = options.len() as f32 * ROW_H > MAX_LIST_H;
        let list_w = width.max(longest + 20.0 + if scrolls { 14.0 } else { 0.0 });
        let mut rows: Vec<Rect> = Vec::with_capacity(options.len());
        let area = Area::new(id.with("popup"))
            .order(Order::Foreground)
            .fixed_pos(rect.left_bottom() + Vec2::new(0.0, 2.0))
            .show(&ctx, |ui| {
                Frame::popup(ui.style()).inner_margin(4).show(ui, |ui| {
                    ui.set_width(list_w);
                    egui::ScrollArea::vertical()
                        .max_height(MAX_LIST_H)
                        .drag_to_scroll(false)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (v, label) in options {
                                let (r, _) = ui.allocate_exact_size(Vec2::new(list_w, ROW_H), Sense::hover());
                                let clip = ui.clip_rect();
                                let pick_r = if scrolls { Rect::from_min_max(r.min, r.max - Vec2::new(14.0, 0.0)) } else { r };
                                let visible = pick_r.intersect(clip);
                                let under = pos.is_some_and(|p| visible.contains(p));
                                let is_cur = current == Some(v);
                                if under {
                                    ui.painter().rect_filled(r, 2.0, ui.visuals().selection.bg_fill);
                                } else if is_cur {
                                    ui.painter().rect_filled(r, 2.0, Color32::from_gray(0x55));
                                }
                                ui.painter().text(
                                    r.left_center() + Vec2::new(8.0, 0.0),
                                    Align2::LEFT_CENTER,
                                    label,
                                    font.clone(),
                                    Color32::WHITE,
                                );
                                if is_cur && !st.scrolled {
                                    ui.scroll_to_rect(r, Some(Align::Center));
                                }
                                rows.push(visible);
                            }
                        });
                });
            });
        st.scrolled = true;
        let popup_rect = area.response.rect;
        if released {
            if let Some(p) = pos {
                if let Some(i) = rows.iter().position(|r| r.contains(p)) {
                    chosen = Some(options[i].0.clone());
                    st.open = false;
                } else if st.opening_press && !rect.contains(p) && !popup_rect.contains(p) {
                    // Pressed on the box, dragged away and let go outside: just close.
                    st.open = false;
                }
            }
            st.opening_press = false;
        }
        if pressed && !press_on_button && pos.is_some_and(|p| !popup_rect.contains(p)) {
            st.open = false;
        }
        if esc {
            st.open = false;
        }
        if st.open {
            ctx.request_repaint();
        }
    }
    ui.data_mut(|d| d.insert_temp(id, st));
    chosen
}
