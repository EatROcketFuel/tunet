use crate::audio::AudioSnapshot;
use crate::config::{AppConfig, Connection, NodeId, ThemeMode};
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2,
};

const NODE_W: f32 = 186.0;
const NODE_H: f32 = 82.0;
const MIC_W: f32 = 176.0;
const MIC_H: f32 = 84.0;
const SOCKET_RADIUS: f32 = 6.5;

#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas_bg: Color32,
    pub grid_dot: Color32,
    pub node_bg: Color32,
    pub node_header_bg: Color32,
    pub mic_header_bg: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub border_idle: Color32,
    pub border_active: Color32,
    pub border_muted: Color32,
    pub wire_audio: Color32,
    pub wire_mic: Color32,
    pub wire_muted: Color32,
    pub socket_in: Color32,
    pub socket_out: Color32,
    pub vu_bg: Color32,
}

impl Palette {
    pub fn for_theme(theme: ThemeMode) -> Self {
        match theme {
            ThemeMode::Dark => Self {
                canvas_bg: Color32::from_rgb(17, 21, 30),
                grid_dot: Color32::from_rgb(38, 46, 64),
                node_bg: Color32::from_rgb(28, 34, 48),
                node_header_bg: Color32::from_rgb(36, 44, 62),
                mic_header_bg: Color32::from_rgb(56, 42, 24),
                text_primary: Color32::from_rgb(236, 242, 250),
                text_secondary: Color32::from_rgb(148, 163, 184),
                border_idle: Color32::from_rgb(64, 76, 98),
                border_active: Color32::from_rgb(34, 197, 94),
                border_muted: Color32::from_rgb(239, 68, 68),
                wire_audio: Color32::from_rgb(56, 189, 248),
                wire_mic: Color32::from_rgb(245, 158, 11),
                wire_muted: Color32::from_rgb(100, 116, 139),
                socket_in: Color32::from_rgb(52, 211, 153),
                socket_out: Color32::from_rgb(56, 189, 248),
                vu_bg: Color32::from_rgb(15, 18, 26),
            },
            ThemeMode::Light => Self {
                canvas_bg: Color32::from_rgb(241, 245, 249),
                grid_dot: Color32::from_rgb(203, 213, 225),
                node_bg: Color32::from_rgb(255, 255, 255),
                node_header_bg: Color32::from_rgb(226, 232, 240),
                mic_header_bg: Color32::from_rgb(254, 243, 199),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(71, 85, 105),
                border_idle: Color32::from_rgb(148, 163, 184),
                border_active: Color32::from_rgb(22, 163, 74),
                border_muted: Color32::from_rgb(220, 38, 38),
                wire_audio: Color32::from_rgb(2, 132, 199),
                wire_mic: Color32::from_rgb(217, 119, 6),
                wire_muted: Color32::from_rgb(148, 163, 184),
                socket_in: Color32::from_rgb(16, 185, 129),
                socket_out: Color32::from_rgb(2, 132, 199),
                vu_bg: Color32::from_rgb(226, 232, 240),
            },
        }
    }
}

#[derive(Default)]
pub struct GraphState {
    pub dragging_wire_from: Option<NodeId>,
    pub dragging_node: Option<NodeId>,
    pub drag_origin_mouse: Pos2,
    pub drag_moved: bool,
    pub context_menu_node: Option<String>, // exe_name
    pub context_menu_pos: Pos2,
    pub new_profile_name: String,
    pub status_toast: Option<String>,
    pub pan_offset: Vec2,
}

pub struct GraphActions {
    pub config_changed: bool,
}

fn eval_cubic_bezier(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let omt = 1.0 - t;
    let x = omt * omt * omt * p0.x
        + 3.0 * omt * omt * t * p1.x
        + 3.0 * omt * t * t * p2.x
        + t * t * t * p3.x;
    let y = omt * omt * omt * p0.y
        + 3.0 * omt * omt * t * p1.y
        + 3.0 * omt * t * t * p2.y
        + t * t * t * p3.y;
    Pos2::new(x, y)
}

fn bezier_controls(start: Pos2, end: Pos2) -> (Pos2, Pos2) {
    let dx = (end.x - start.x).abs().max(55.0) * 0.55;
    (Pos2::new(start.x + dx, start.y), Pos2::new(end.x - dx, end.y))
}

fn draw_bezier_wire(
    painter: &egui::Painter,
    start: Pos2,
    end: Pos2,
    color: Color32,
    width: f32,
) {
    let (c1, c2) = bezier_controls(start, end);
    let steps = 28;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        pts.push(eval_cubic_bezier(start, c1, c2, end, t));
    }
    painter.add(Shape::line(pts, Stroke::new(width, color)));
}

fn draw_vu_bar(painter: &egui::Painter, rect: Rect, level: f32, bg: Color32) {
    painter.rect_filled(rect, CornerRadius::same(3), bg);
    let clamped = level.clamp(0.0, 1.0);
    if clamped > 0.005 {
        let fill_w = rect.width() * clamped;
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        let col = if clamped > 0.85 {
            Color32::from_rgb(239, 68, 68)
        } else if clamped > 0.6 {
            Color32::from_rgb(234, 179, 8)
        } else {
            Color32::from_rgb(34, 197, 94)
        };
        painter.rect_filled(fill_rect, CornerRadius::same(3), col);
    }
}

pub fn draw_node_graph(
    ui: &mut Ui,
    cfg: &mut AppConfig,
    snap: &AudioSnapshot,
    state: &mut GraphState,
) -> GraphActions {
    let mut actions = GraphActions {
        config_changed: false,
    };
    let pal = Palette::for_theme(cfg.theme);

    let avail = ui.available_size();
    let (canvas_rect, canvas_resp) =
        ui.allocate_exact_size(avail, Sense::click_and_drag());
    let painter = ui.painter_at(canvas_rect);

    // Canvas background + Blender-like dot grid
    painter.rect_filled(canvas_rect, CornerRadius::same(6), pal.canvas_bg);
    let grid_step = 24.0;
    let off_x = state.pan_offset.x.rem_euclid(grid_step);
    let off_y = state.pan_offset.y.rem_euclid(grid_step);
    let mut gx = canvas_rect.left() + off_x;
    while gx < canvas_rect.right() {
        let mut gy = canvas_rect.top() + off_y;
        while gy < canvas_rect.bottom() {
            painter.circle_filled(Pos2::new(gx, gy), 1.1, pal.grid_dot);
            gy += grid_step;
        }
        gx += grid_step;
    }

    // Middle-mouse drag to pan canvas
    if canvas_resp.dragged_by(egui::PointerButton::Middle) {
        state.pan_offset += canvas_resp.drag_delta();
    }

    let origin = canvas_rect.min + state.pan_offset;

    // Helper closures for node rects & socket positions
    let mic_rect = Rect::from_min_size(
        origin + Vec2::new(cfg.physical_mic_pos[0], cfg.physical_mic_pos[1]),
        Vec2::new(MIC_W, MIC_H),
    );
    let mic_out_socket = Pos2::new(mic_rect.right(), mic_rect.center().y);

    let node_rect_for = |pos: [f32; 2]| {
        Rect::from_min_size(origin + Vec2::new(pos[0], pos[1]), Vec2::new(NODE_W, NODE_H))
    };

    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
    let primary_released = ui.input(|i| i.pointer.primary_released());
    let secondary_clicked = ui.input(|i| i.pointer.secondary_clicked());

    // 1. Draw existing Bézier connections (+ clickable midpoint disconnect pill)
    let mut conn_to_remove: Option<usize> = None;
    for (idx, conn) in cfg.connections.iter().enumerate() {
        let start = match &conn.from {
            NodeId::PhysicalMic => Some(mic_out_socket),
            NodeId::Process(exe) => cfg
                .nodes
                .iter()
                .find(|n| &n.exe_name == exe)
                .map(|n| {
                    let r = node_rect_for(n.pos);
                    Pos2::new(r.right(), r.center().y)
                }),
        };
        let end_node = cfg.nodes.iter().find(|n| n.exe_name == conn.to);
        let (Some(p0), Some(dst_node)) = (start, end_node) else {
            continue;
        };
        let dst_rect = node_rect_for(dst_node.pos);
        let p3 = Pos2::new(dst_rect.left(), dst_rect.center().y);

        let is_mic = matches!(conn.from, NodeId::PhysicalMic);
        let is_muted = dst_node.muted_except_mic && !is_mic;
        let wire_col = if is_muted {
            pal.wire_muted
        } else if is_mic {
            pal.wire_mic
        } else {
            pal.wire_audio
        };

        let (c1, c2) = bezier_controls(p0, p3);
        let mid = eval_cubic_bezier(p0, c1, c2, p3, 0.5);
        let near_mid = pointer_pos
            .map(|mp| mp.distance(mid) < 13.0)
            .unwrap_or(false);

        draw_bezier_wire(&painter, p0, p3, wire_col, if near_mid { 3.5 } else { 2.4 });

        if near_mid {
            painter.circle_filled(mid, 9.0, Color32::from_rgb(220, 38, 38));
            painter.text(
                mid,
                Align2::CENTER_CENTER,
                "×",
                FontId::proportional(13.0),
                Color32::WHITE,
            );
            if primary_pressed {
                conn_to_remove = Some(idx);
            }
        }
    }
    if let Some(idx) = conn_to_remove {
        let removed_to = cfg.connections[idx].to.clone();
        cfg.connections.remove(idx);
        cfg.sync_node_to_profile_file(&removed_to);
        actions.config_changed = true;
    }

    // 2. Draw active wire being dragged
    if let (Some(ref from_id), Some(mp)) = (&state.dragging_wire_from, pointer_pos) {
        let start = match from_id {
            NodeId::PhysicalMic => Some(mic_out_socket),
            NodeId::Process(exe) => cfg
                .nodes
                .iter()
                .find(|n| &n.exe_name == exe)
                .map(|n| {
                    let r = node_rect_for(n.pos);
                    Pos2::new(r.right(), r.center().y)
                }),
        };
        if let Some(p0) = start {
            draw_bezier_wire(&painter, p0, mp, pal.wire_audio, 2.5);
        }
    }

    // 3. Draw Base Non-Deletable Physical Mic Node
    {
        painter.rect_filled(mic_rect, CornerRadius::same(8), pal.node_bg);
        let header_rect = Rect::from_min_size(mic_rect.min, Vec2::new(MIC_W, 24.0));
        painter.rect_filled(
            header_rect,
            CornerRadius {
                nw: 8,
                ne: 8,
                sw: 0,
                se: 0,
            },
            pal.mic_header_bg,
        );
        painter.rect_stroke(
            mic_rect,
            CornerRadius::same(8),
            Stroke::new(2.0_f32, pal.wire_mic),
            egui::StrokeKind::Outside,
        );
        painter.text(
            Pos2::new(mic_rect.left() + 10.0, mic_rect.top() + 12.0),
            Align2::LEFT_CENTER,
            "Физ. микрофон",
            FontId::proportional(12.5),
            pal.text_primary,
        );

        // VU bar
        let vu_rect = Rect::from_min_size(
            Pos2::new(mic_rect.left() + 10.0, mic_rect.top() + 31.0),
            Vec2::new(MIC_W - 24.0, 6.0),
        );
        draw_vu_bar(&painter, vu_rect, snap.mic_vu, pal.vu_bg);

        // Volume slider inside Physical Mic node
        let slider_rect = Rect::from_min_size(
            Pos2::new(mic_rect.left() + 10.0, mic_rect.top() + 44.0),
            Vec2::new(MIC_W - 24.0, 26.0),
        );
        let mut slider_ui = ui.new_child(egui::UiBuilder::new().max_rect(slider_rect));
        slider_ui.horizontal(|ui| {
            let mut pct = (cfg.physical_mic_volume * 100.0).round();
            if ui
                .add(
                    egui::Slider::new(&mut pct, 0.0..=200.0)
                        .suffix("%")
                        .show_value(true),
                )
                .changed()
            {
                cfg.physical_mic_volume = (pct / 100.0).clamp(0.0, 2.0);
                actions.config_changed = true;
            }
        });

        // Output socket
        let hover_mic_out = pointer_pos
            .map(|mp| mp.distance(mic_out_socket) <= SOCKET_RADIUS + 4.0)
            .unwrap_or(false);
        painter.circle_filled(
            mic_out_socket,
            if hover_mic_out {
                SOCKET_RADIUS + 1.5
            } else {
                SOCKET_RADIUS
            },
            pal.wire_mic,
        );
        painter.circle_stroke(mic_out_socket, SOCKET_RADIUS, Stroke::new(1.5_f32, pal.node_bg));

        if primary_pressed && hover_mic_out {
            state.dragging_wire_from = Some(NodeId::PhysicalMic);
        } else if primary_pressed
            && pointer_pos.map(|mp| header_rect.contains(mp)).unwrap_or(false)
            && state.dragging_wire_from.is_none()
        {
            state.dragging_node = Some(NodeId::PhysicalMic);
            state.drag_origin_mouse = pointer_pos.unwrap_or_default();
            state.drag_moved = false;
        }
    }

    // 4. Draw Process Nodes
    let mut clicked_mute_exe: Option<String> = None;
    let mut open_ctx_for: Option<(String, Pos2)> = None;

    for node in &cfg.nodes {
        let r = node_rect_for(node.pos);
        let in_sock = Pos2::new(r.left(), r.center().y);
        let out_sock = Pos2::new(r.right(), r.center().y);

        let is_running = snap.active_processes.contains(&node.exe_name);
        let has_incoming = cfg.connections.iter().any(|c| c.to == node.exe_name);

        let border_col = if node.muted_except_mic {
            pal.border_muted
        } else if has_incoming || node.virtual_mic_device_id.is_some() {
            pal.border_active
        } else {
            pal.border_idle
        };
        let border_w = if node.muted_except_mic { 2.6_f32 } else { 2.0_f32 };

        // Node body
        painter.rect_filled(r, CornerRadius::same(8), pal.node_bg);
        let header_rect = Rect::from_min_size(r.min, Vec2::new(NODE_W, 24.0));
        painter.rect_filled(
            header_rect,
            CornerRadius {
                nw: 8,
                ne: 8,
                sw: 0,
                se: 0,
            },
            pal.node_header_bg,
        );
        painter.rect_stroke(
            r,
            CornerRadius::same(8),
            Stroke::new(border_w, border_col),
            egui::StrokeKind::Outside,
        );

        // Active status dot + name
        let dot_col = if is_running {
            Color32::from_rgb(34, 197, 94)
        } else {
            Color32::from_rgb(100, 116, 139)
        };
        painter.circle_filled(Pos2::new(r.left() + 12.0, r.top() + 12.0), 4.0, dot_col);
        painter.text(
            Pos2::new(r.left() + 22.0, r.top() + 12.0),
            Align2::LEFT_CENTER,
            &node.display_name,
            FontId::proportional(12.5),
            pal.text_primary,
        );

        // Muted badge if muted_except_mic
        if node.muted_except_mic {
            let badge_rect = Rect::from_min_size(
                Pos2::new(r.right() - 72.0, r.top() + 4.0),
                Vec2::new(66.0, 16.0),
            );
            painter.rect_filled(badge_rect, CornerRadius::same(4), pal.border_muted);
            painter.text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                "ТОЛЬКО МИК",
                FontId::proportional(9.0),
                Color32::WHITE,
            );
        }

        // Virtual mic subtitle
        let vmic_label = node
            .virtual_mic_device_id
            .as_ref()
            .and_then(|id| snap.render_devices.iter().find(|d| &d.id == id))
            .map(|d| d.name.as_str())
            .unwrap_or("Вирт. мик не выбран");
        let short_vmic: String = if vmic_label.chars().count() > 24 {
            format!("{}…", vmic_label.chars().take(23).collect::<String>())
        } else {
            vmic_label.to_string()
        };
        painter.text(
            Pos2::new(r.left() + 10.0, r.top() + 34.0),
            Align2::LEFT_CENTER,
            &short_vmic,
            FontId::proportional(10.5),
            pal.text_secondary,
        );

        // Profile tag
        painter.text(
            Pos2::new(r.left() + 10.0, r.top() + 49.0),
            Align2::LEFT_CENTER,
            format!("Профиль: {}", node.active_profile),
            FontId::proportional(10.0),
            pal.text_secondary,
        );

        // Dual VU bars: captured process audio (OUT) and mixed virtual mic (IN)
        let out_vu = snap.node_out_vu.get(&node.exe_name).copied().unwrap_or(0.0);
        let in_vu = snap.node_in_vu.get(&node.exe_name).copied().unwrap_or(0.0);
        let vu_in_rect = Rect::from_min_size(
            Pos2::new(r.left() + 10.0, r.bottom() - 18.0),
            Vec2::new((NODE_W - 28.0) * 0.5, 5.0),
        );
        let vu_out_rect = Rect::from_min_size(
            Pos2::new(vu_in_rect.right() + 8.0, r.bottom() - 18.0),
            Vec2::new((NODE_W - 28.0) * 0.5, 5.0),
        );
        draw_vu_bar(&painter, vu_in_rect, in_vu, pal.vu_bg);
        draw_vu_bar(&painter, vu_out_rect, out_vu, pal.vu_bg);

        // Input & Output sockets
        let hover_in = pointer_pos
            .map(|mp| mp.distance(in_sock) <= SOCKET_RADIUS + 5.0)
            .unwrap_or(false);
        let hover_out = pointer_pos
            .map(|mp| mp.distance(out_sock) <= SOCKET_RADIUS + 5.0)
            .unwrap_or(false);

        painter.circle_filled(
            in_sock,
            if hover_in {
                SOCKET_RADIUS + 1.5
            } else {
                SOCKET_RADIUS
            },
            pal.socket_in,
        );
        painter.circle_stroke(in_sock, SOCKET_RADIUS, Stroke::new(1.5_f32, pal.node_bg));

        painter.circle_filled(
            out_sock,
            if hover_out {
                SOCKET_RADIUS + 1.5
            } else {
                SOCKET_RADIUS
            },
            pal.socket_out,
        );
        painter.circle_stroke(out_sock, SOCKET_RADIUS, Stroke::new(1.5_f32, pal.node_bg));

        // Interactions
        if primary_pressed && hover_out {
            state.dragging_wire_from = Some(NodeId::Process(node.exe_name.clone()));
            state.context_menu_node = None;
        } else if primary_pressed
            && !hover_in
            && pointer_pos.map(|mp| r.contains(mp)).unwrap_or(false)
            && state.dragging_wire_from.is_none()
        {
            state.dragging_node = Some(NodeId::Process(node.exe_name.clone()));
            state.drag_origin_mouse = pointer_pos.unwrap_or_default();
            state.drag_moved = false;
            state.context_menu_node = None;
        }

        if secondary_clicked && pointer_pos.map(|mp| r.contains(mp)).unwrap_or(false) {
            open_ctx_for = Some((node.exe_name.clone(), pointer_pos.unwrap_or(r.center())));
        }
    }

    if let Some((exe, pos)) = open_ctx_for {
        state.context_menu_node = Some(exe);
        state.context_menu_pos = pos;
    }

    // 5. Handle node dragging & LMB click-to-mute detection
    if let Some(ref drag_id) = state.dragging_node.clone() {
        if primary_down {
            let delta = ui.input(|i| i.pointer.delta());
            if let Some(mp) = pointer_pos {
                if mp.distance(state.drag_origin_mouse) > 5.0 {
                    state.drag_moved = true;
                }
            }
            if state.drag_moved && delta != Vec2::ZERO {
                match drag_id {
                    NodeId::PhysicalMic => {
                        cfg.physical_mic_pos[0] += delta.x;
                        cfg.physical_mic_pos[1] += delta.y;
                    }
                    NodeId::Process(exe) => {
                        if let Some(n) = cfg.nodes.iter_mut().find(|n| &n.exe_name == exe) {
                            n.pos[0] += delta.x;
                            n.pos[1] += delta.y;
                        }
                    }
                }
            }
        }
        if primary_released {
            if !state.drag_moved {
                if let NodeId::Process(exe) = drag_id {
                    clicked_mute_exe = Some(exe.clone());
                }
            } else {
                actions.config_changed = true;
            }
            state.dragging_node = None;
        }
    }

    if let Some(exe) = clicked_mute_exe {
        if let Some(n) = cfg.nodes.iter_mut().find(|n| n.exe_name == exe) {
            n.muted_except_mic = !n.muted_except_mic;
        }
        cfg.sync_node_to_profile_file(&exe);
        actions.config_changed = true;
    }

    // 6. Handle wire drop onto an input socket
    if primary_released {
        if let Some(from_id) = state.dragging_wire_from.take() {
            if let Some(mp) = pointer_pos {
                for node in &cfg.nodes {
                    let r = node_rect_for(node.pos);
                    let in_sock = Pos2::new(r.left(), r.center().y);
                    if mp.distance(in_sock) <= SOCKET_RADIUS + 14.0 {
                        // Prevent self-connection & duplicates
                        let is_self = match &from_id {
                            NodeId::Process(src) => src == &node.exe_name,
                            NodeId::PhysicalMic => false,
                        };
                        let exists = cfg
                            .connections
                            .iter()
                            .any(|c| c.from == from_id && c.to == node.exe_name);
                        if !is_self && !exists {
                            let target_exe = node.exe_name.clone();
                            cfg.connections.push(Connection {
                                from: from_id.clone(),
                                to: target_exe.clone(),
                                volume: 1.0,
                            });
                            cfg.sync_node_to_profile_file(&target_exe);
                            actions.config_changed = true;
                        }
                        break;
                    }
                }
            }
        }
    }

    // Close context menu if clicking empty canvas
    if primary_pressed && canvas_resp.hovered() && state.dragging_node.is_none() {
        state.context_menu_node = None;
    }

    // 7. RMB Context Menu Popup for a Process Node
    if let Some(ctx_exe) = state.context_menu_node.clone() {
        let mut keep_open = true;
        let mut delete_node = false;
        let menu_pos = Pos2::new(
            state
                .context_menu_pos
                .x
                .min(canvas_rect.right() - 275.0)
                .max(canvas_rect.left() + 8.0),
            state
                .context_menu_pos
                .y
                .min(canvas_rect.bottom() - 280.0)
                .max(canvas_rect.top() + 8.0),
        );

        egui::Area::new(egui::Id::new("node_context_menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(menu_pos)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .corner_radius(CornerRadius::same(8))
                    .show(ui, |ui| {
                        ui.set_width(265.0);

                        let Some(node_idx) = cfg.nodes.iter().position(|n| n.exe_name == ctx_exe)
                        else {
                            keep_open = false;
                            return;
                        };

                        ui.horizontal(|ui| {
                            ui.strong(&cfg.nodes[node_idx].display_name);
                            ui.label(
                                egui::RichText::new(format!("({})", cfg.nodes[node_idx].exe_name))
                                    .small()
                                    .weak(),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("×").clicked() {
                                    keep_open = false;
                                }
                            });
                        });
                        ui.separator();

                        // Virtual Mic selector
                        ui.label(egui::RichText::new("Виртуальный микрофон узла:").strong().small());
                        let cur_dev = cfg.nodes[node_idx].virtual_mic_device_id.clone();
                        let cur_label = cur_dev
                            .as_ref()
                            .and_then(|id| snap.render_devices.iter().find(|d| &d.id == id))
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| "Не выбран".to_string());

                        egui::ComboBox::from_id_salt("ctx_vmic_combo")
                            .selected_text(cur_label)
                            .width(250.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(cur_dev.is_none(), "Не выбран")
                                    .clicked()
                                {
                                    cfg.nodes[node_idx].virtual_mic_device_id = None;
                                    cfg.sync_node_to_profile_file(&ctx_exe);
                                    actions.config_changed = true;
                                }
                                for dev in &snap.render_devices {
                                    let selected = cur_dev.as_deref() == Some(dev.id.as_str());
                                    let label = if dev.is_sound_router_cable {
                                        format!("★ {}", dev.name)
                                    } else {
                                        dev.name.clone()
                                    };
                                    if ui.selectable_label(selected, label).clicked() {
                                        cfg.nodes[node_idx].virtual_mic_device_id =
                                            Some(dev.id.clone());
                                        cfg.sync_node_to_profile_file(&ctx_exe);
                                        actions.config_changed = true;
                                    }
                                }
                            });

                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new("Громкость входящих источников:")
                                .strong()
                                .small(),
                        );

                        let incoming_indices: Vec<usize> = cfg
                            .connections
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.to == ctx_exe)
                            .map(|(i, _)| i)
                            .collect();

                        if incoming_indices.is_empty() {
                            ui.label(
                                egui::RichText::new("Нет подключённых источников")
                                    .small()
                                    .weak(),
                            );
                        } else {
                            let mut rm_conn = None;
                            for ci in incoming_indices {
                                let src_label = match &cfg.connections[ci].from {
                                    NodeId::PhysicalMic => "Физ. микрофон".to_string(),
                                    NodeId::Process(src_exe) => cfg
                                        .nodes
                                        .iter()
                                        .find(|n| &n.exe_name == src_exe)
                                        .map(|n| n.display_name.clone())
                                        .unwrap_or_else(|| src_exe.clone()),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(src_label).small());
                                    let mut pct = (cfg.connections[ci].volume * 100.0).round();
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut pct, 0.0..=200.0)
                                                .suffix("%"),
                                        )
                                        .changed()
                                    {
                                        cfg.connections[ci].volume = (pct / 100.0).clamp(0.0, 2.0);
                                        cfg.sync_node_to_profile_file(&ctx_exe);
                                        actions.config_changed = true;
                                    }
                                    if ui.small_button("×").clicked() {
                                        rm_conn = Some(ci);
                                    }
                                });
                            }
                            if let Some(ci) = rm_conn {
                                cfg.connections.remove(ci);
                                cfg.sync_node_to_profile_file(&ctx_exe);
                                actions.config_changed = true;
                            }
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(
                            egui::RichText::new("Профиль и конфиг-файл узла:")
                                .strong()
                                .small(),
                        );

                        let mut ncfg = cfg.load_node_config(&ctx_exe);
                        let active_prof = cfg.nodes[node_idx].active_profile.clone();

                        egui::ComboBox::from_id_salt("ctx_profile_combo")
                            .selected_text(&active_prof)
                            .width(250.0)
                            .show_ui(ui, |ui| {
                                let names: Vec<String> = ncfg.profiles.keys().cloned().collect();
                                for pname in names {
                                    if ui
                                        .selectable_label(pname == active_prof, &pname)
                                        .clicked()
                                    {
                                        ncfg.active_profile = pname.clone();
                                        cfg.apply_node_config_file(&ctx_exe, &ncfg, None);
                                        cfg.save_node_config(&ctx_exe, &ncfg);
                                        actions.config_changed = true;
                                    }
                                }
                            });

                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.new_profile_name)
                                    .hint_text("Новый профиль...")
                                    .desired_width(165.0),
                            );
                            if ui.button("Создать").clicked() {
                                let trimmed = state.new_profile_name.trim().to_string();
                                if !trimmed.is_empty() {
                                    ncfg.active_profile = trimmed.clone();
                                    ncfg.profiles.entry(trimmed.clone()).or_default();
                                    cfg.nodes[node_idx].active_profile = trimmed;
                                    cfg.save_node_config(&ctx_exe, &ncfg);
                                    cfg.sync_node_to_profile_file(&ctx_exe);
                                    state.new_profile_name.clear();
                                    actions.config_changed = true;
                                }
                            }
                        });

                        ui.horizontal(|ui| {
                            if ui.button("Загрузить .json").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("JSON конфиг", &["json"])
                                    .pick_file()
                                {
                                    match cfg.import_node_config_from_path(&ctx_exe, &path) {
                                        Ok(()) => {
                                            state.status_toast =
                                                Some("Конфиг узла загружен".to_string());
                                            actions.config_changed = true;
                                        }
                                        Err(e) => state.status_toast = Some(e),
                                    }
                                }
                            }
                            if ui.button("Сохранить .json").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("JSON конфиг", &["json"])
                                    .set_file_name(format!("{}.json", ctx_exe))
                                    .save_file()
                                {
                                    match cfg.export_node_config_to_path(&ctx_exe, &path) {
                                        Ok(()) => {
                                            state.status_toast =
                                                Some("Конфиг узла сохранён".to_string());
                                        }
                                        Err(e) => state.status_toast = Some(e),
                                    }
                                }
                            }
                        });

                        ui.add_space(4.0);
                        ui.separator();
                        if ui
                            .button(
                                egui::RichText::new("Удалить узел")
                                    .color(Color32::from_rgb(239, 68, 68)),
                            )
                            .clicked()
                        {
                            delete_node = true;
                            keep_open = false;
                        }
                    });
            });

        if delete_node {
            cfg.nodes.retain(|n| n.exe_name != ctx_exe);
            cfg.connections.retain(|c| {
                c.to != ctx_exe && c.from != NodeId::Process(ctx_exe.clone())
            });
            actions.config_changed = true;
        }
        if !keep_open {
            state.context_menu_node = None;
        }
    }

    actions
}
