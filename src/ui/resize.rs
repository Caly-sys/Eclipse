use egui::{
    pos2, vec2, Color32, Context, CursorIcon, LayerId, Order, Pos2, Rect, ResizeDirection,
    Rounding, Stroke, ViewportCommand,
};

/// Edge grab thickness in logical pixels along non-corner borders.
pub const EDGE_MARGIN: f32 = 8.0;

/// Square corner grab thickness in logical pixels (prioritized over edges).
pub const CORNER_MARGIN: f32 = 14.0;

/// Small outward tolerance in logical pixels for outer-pixel and fractional-DPI hit-testing.
pub const BOUNDARY_TOLERANCE: f32 = 2.0;

const RESIZE_VISUALS_LAYER_ID: &str = "frameless_resize_visuals";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResizeStripDef {
    pub direction: ResizeDirection,
    pub cursor: CursorIcon,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FramelessResizeState {
    pub active_resize_cursor: Option<CursorIcon>,
    pub resize_claimed_pointer: bool,
    pub active_strip: Option<(Rect, ResizeDirection, CursorIcon)>,
}

impl FramelessResizeState {
    pub fn is_resizing(&self) -> bool {
        self.active_resize_cursor.is_some() || self.resize_claimed_pointer
    }
}

/// Computes the 8 non-overlapping resize strips pinned to `screen`.
/// Corners are listed first so diagonal hits take priority over edges.
pub fn get_resize_strips(screen: Rect) -> [ResizeStripDef; 8] {
    let corner_w = CORNER_MARGIN.min(screen.width() * 0.5);
    let corner_h = CORNER_MARGIN.min(screen.height() * 0.5);
    let edge_w = EDGE_MARGIN.min(screen.width() * 0.5);
    let edge_h = EDGE_MARGIN.min(screen.height() * 0.5);

    [
        // 1. NorthWest corner
        ResizeStripDef {
            direction: ResizeDirection::NorthWest,
            cursor: CursorIcon::ResizeNwSe,
            rect: Rect::from_min_size(screen.min, vec2(corner_w, corner_h)),
        },
        // 2. NorthEast corner
        ResizeStripDef {
            direction: ResizeDirection::NorthEast,
            cursor: CursorIcon::ResizeNeSw,
            rect: Rect::from_min_max(
                pos2(screen.max.x - corner_w, screen.min.y),
                pos2(screen.max.x, screen.min.y + corner_h),
            ),
        },
        // 3. SouthWest corner
        ResizeStripDef {
            direction: ResizeDirection::SouthWest,
            cursor: CursorIcon::ResizeNeSw,
            rect: Rect::from_min_max(
                pos2(screen.min.x, screen.max.y - corner_h),
                pos2(screen.min.x + corner_w, screen.max.y),
            ),
        },
        // 4. SouthEast corner
        ResizeStripDef {
            direction: ResizeDirection::SouthEast,
            cursor: CursorIcon::ResizeNwSe,
            rect: Rect::from_min_max(
                pos2(screen.max.x - corner_w, screen.max.y - corner_h),
                screen.max,
            ),
        },
        // 5. West (left) edge
        ResizeStripDef {
            direction: ResizeDirection::West,
            cursor: CursorIcon::ResizeHorizontal,
            rect: Rect::from_min_max(
                pos2(screen.min.x, screen.min.y + corner_h),
                pos2(screen.min.x + edge_w, screen.max.y - corner_h),
            ),
        },
        // 6. East (right) edge
        ResizeStripDef {
            direction: ResizeDirection::East,
            cursor: CursorIcon::ResizeHorizontal,
            rect: Rect::from_min_max(
                pos2(screen.max.x - edge_w, screen.min.y + corner_h),
                pos2(screen.max.x, screen.max.y - corner_h),
            ),
        },
        // 7. South (bottom) edge
        ResizeStripDef {
            direction: ResizeDirection::South,
            cursor: CursorIcon::ResizeVertical,
            rect: Rect::from_min_max(
                pos2(screen.min.x + corner_w, screen.max.y - edge_h),
                pos2(screen.max.x - corner_w, screen.max.y),
            ),
        },
        // 8. North (top) edge
        ResizeStripDef {
            direction: ResizeDirection::North,
            cursor: CursorIcon::ResizeVertical,
            rect: Rect::from_min_max(
                pos2(screen.min.x + corner_w, screen.min.y),
                pos2(screen.max.x - corner_w, screen.min.y + edge_h),
            ),
        },
    ]
}

/// Hit-tests `pos` against the 8 resize zones of a frameless window.
/// Clamps outer-pixel coordinates within `BOUNDARY_TOLERANCE` back onto the perimeter
/// so DPI-rounded border clicks still trigger resize.
pub fn detect_resize_zone(
    rect: Rect,
    pos: Pos2,
) -> Option<(Rect, ResizeDirection, CursorIcon)> {
    if rect.width() < 30.0 || rect.height() < 30.0 {
        return None;
    }
    if !rect.expand(BOUNDARY_TOLERANCE).contains(pos) {
        return None;
    }

    let clamped = pos2(
        pos.x.clamp(rect.min.x, rect.max.x),
        pos.y.clamp(rect.min.y, rect.max.y),
    );

    for strip in get_resize_strips(rect) {
        if strip.rect.contains(clamped) {
            return Some((strip.rect, strip.direction, strip.cursor));
        }
    }

    None
}

/// Returns true when viewport resize handles must be disabled (maximized or fullscreen).
pub fn is_window_maximized_or_fullscreen(ctx: &Context, is_app_fullscreen: bool) -> bool {
    is_app_fullscreen
        || ctx.input(|i| {
            i.viewport().maximized == Some(true) || i.viewport().fullscreen == Some(true)
        })
}

/// Returns true only if an open floating popup, dropdown, or modal (`Order::Middle` or
/// `Order::Foreground`, excluding our own visuals layer) actually covers `pos`.
pub fn pointer_covered_by_overlay(ctx: &Context, pos: Pos2) -> bool {
    let visuals_id = egui::Id::new(RESIZE_VISUALS_LAYER_ID);
    matches!(
        ctx.layer_id_at(pos),
        Some(layer)
            if matches!(layer.order, Order::Middle | Order::Foreground)
                && layer.id != visuals_id
    )
}

/// Insets `titlebar_rect` below the top `EDGE_MARGIN` and between the `CORNER_MARGIN` zones
/// when `reserve_resize_edges` is true so `StartDrag` never steals `North`/`NW`/`NE` resize.
pub fn titlebar_drag_rect(
    titlebar_rect: Rect,
    screen_rect: Rect,
    reserve_resize_edges: bool,
) -> Rect {
    if !reserve_resize_edges {
        return titlebar_rect;
    }

    let min_x = titlebar_rect
        .min
        .x
        .max(screen_rect.min.x + CORNER_MARGIN);
    let max_x = titlebar_rect
        .max
        .x
        .min(screen_rect.max.x - CORNER_MARGIN)
        .max(min_x);
    let min_y = titlebar_rect
        .min
        .y
        .max(screen_rect.min.y + EDGE_MARGIN);
    let max_y = titlebar_rect.max.y.max(min_y);

    Rect::from_min_max(pos2(min_x, min_y), pos2(max_x, max_y))
}

/// Returns true when the current pointer hover or active press origin sits inside a resize zone.
pub fn pointer_in_resize_zone(ctx: &Context, screen_rect: Rect, is_app_fullscreen: bool) -> bool {
    if is_window_maximized_or_fullscreen(ctx, is_app_fullscreen) {
        return false;
    }

    ctx.input(|i| {
        let hovering = i
            .pointer
            .hover_pos()
            .is_some_and(|p| detect_resize_zone(screen_rect, p).is_some());
        let pressing_from_edge = (i.pointer.primary_down() || i.pointer.primary_pressed())
            && i.pointer
                .press_origin()
                .is_some_and(|p| detect_resize_zone(screen_rect, p).is_some());
        hovering || pressing_from_edge
    })
}

/// Paints subtle edge hairline on hover and a bottom-right corner grip on `Order::Foreground`.
/// Strictly non-interactive paint-only feedback.
pub fn paint_resize_visuals(
    ctx: &Context,
    screen: Rect,
    active_strip: Option<(Rect, ResizeDirection, CursorIcon)>,
    accent: Color32,
) {
    let painter = ctx.layer_painter(LayerId::new(
        Order::Foreground,
        egui::Id::new(RESIZE_VISUALS_LAYER_ID),
    ));

    let grip_color = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 100);
    let grip_stroke = Stroke::new(1.5_f32, grip_color);
    let br = screen.max;
    for offset in [4.0_f32, 8.0_f32, 12.0_f32] {
        painter.line_segment(
            [
                pos2(br.x - offset, br.y - 2.0_f32),
                pos2(br.x - 2.0_f32, br.y - offset),
            ],
            grip_stroke,
        );
    }

    if let Some((strip_rect, dir, _)) = active_strip {
        let stroke_color = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 150);
        let stroke = Stroke::new(2.0_f32, stroke_color);

        match dir {
            ResizeDirection::North => {
                painter.line_segment(
                    [
                        pos2(strip_rect.min.x, strip_rect.min.y + 1.0_f32),
                        pos2(strip_rect.max.x, strip_rect.min.y + 1.0_f32),
                    ],
                    stroke,
                );
            }
            ResizeDirection::South => {
                painter.line_segment(
                    [
                        pos2(strip_rect.min.x, strip_rect.max.y - 1.0_f32),
                        pos2(strip_rect.max.x, strip_rect.max.y - 1.0_f32),
                    ],
                    stroke,
                );
            }
            ResizeDirection::West => {
                painter.line_segment(
                    [
                        pos2(strip_rect.min.x + 1.0_f32, strip_rect.min.y),
                        pos2(strip_rect.min.x + 1.0_f32, strip_rect.max.y),
                    ],
                    stroke,
                );
            }
            ResizeDirection::East => {
                painter.line_segment(
                    [
                        pos2(strip_rect.max.x - 1.0_f32, strip_rect.min.y),
                        pos2(strip_rect.max.x - 1.0_f32, strip_rect.max.y),
                    ],
                    stroke,
                );
            }
            _ => {
                painter.rect_stroke(strip_rect, Rounding::ZERO, stroke);
            }
        }
    }
}

/// Hit-tests native screen-space window bounds `(left, top, right, bottom)` against pointer `(x, y)`
/// scaled by `scale` (`pixels_per_point`). Rejects points inside open `overlay_rects` (in logical
/// window-relative coordinates) so foreground popups and modals keep normal client interaction.
#[allow(clippy::too_many_arguments)]
pub fn hit_test_window_rect(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    x: i32,
    y: i32,
    scale: f32,
    overlay_rects: &[[f32; 4]],
) -> Option<ResizeDirection> {
    let width = right.saturating_sub(left);
    let height = bottom.saturating_sub(top);
    if width < 60 || height < 60 {
        return None;
    }
    if x < left || x > right || y < top || y > bottom {
        return None;
    }

    let safe_scale = scale.max(0.5);
    let lx = (x - left) as f32 / safe_scale;
    let ly = (y - top) as f32 / safe_scale;
    for r in overlay_rects {
        if lx >= r[0] && lx <= r[2] && ly >= r[1] && ly <= r[3] {
            return None;
        }
    }

    let edge = (EDGE_MARGIN * safe_scale).round().max(8.0) as i32;
    let corner = (CORNER_MARGIN * safe_scale).round().max(14.0) as i32;

    let near_left = x - left <= corner;
    let near_right = right - x <= corner;
    let near_top = y - top <= corner;
    let near_bottom = bottom - y <= corner;

    if near_top && near_left {
        return Some(ResizeDirection::NorthWest);
    }
    if near_top && near_right {
        return Some(ResizeDirection::NorthEast);
    }
    if near_bottom && near_left {
        return Some(ResizeDirection::SouthWest);
    }
    if near_bottom && near_right {
        return Some(ResizeDirection::SouthEast);
    }

    if y - top <= edge {
        Some(ResizeDirection::North)
    } else if bottom - y <= edge {
        Some(ResizeDirection::South)
    } else if x - left <= edge {
        Some(ResizeDirection::West)
    } else if right - x <= edge {
        Some(ResizeDirection::East)
    } else {
        None
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn collect_overlay_rects(ctx: &Context) -> Vec<[f32; 4]> {
    let visuals_id = egui::Id::new(RESIZE_VISUALS_LAYER_ID);
    ctx.memory(|mem| {
        let areas = mem.areas();
        mem.layer_ids()
            .filter(|layer| {
                matches!(layer.order, Order::Middle | Order::Foreground)
                    && layer.id != visuals_id
                    && areas.is_visible(layer)
            })
            .filter_map(|layer| mem.area_rect(layer.id))
            .map(|r| [r.min.x, r.min.y, r.max.x, r.max.y])
            .collect()
    })
}

#[cfg(windows)]
mod win32_resize {
    use super::{collect_overlay_rects, hit_test_window_rect};
    use egui::{Context, ResizeDirection};
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetWindowRect, IsZoomed, HTBORDER, HTBOTTOM,
        HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
        HTTOPRIGHT, WM_NCHITTEST, WNDPROC,
    };

    static SUBCLASSED_HWND: AtomicIsize = AtomicIsize::new(0);
    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
    static DPI_SCALE_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
    static RESIZE_SUPPRESSED: AtomicBool = AtomicBool::new(false);
    static OVERLAY_RECTS: Mutex<Vec<[f32; 4]>> = Mutex::new(Vec::new());

    pub fn sync_state(ctx: &Context, suppressed: bool) {
        DPI_SCALE_BITS.store(ctx.pixels_per_point().to_bits(), Ordering::Relaxed);
        RESIZE_SUPPRESSED.store(suppressed, Ordering::Relaxed);
        if let Ok(mut guard) = OVERLAY_RECTS.try_lock() {
            if suppressed {
                guard.clear();
            } else {
                *guard = collect_overlay_rects(ctx);
            }
        }
        #[cfg(not(test))]
        ensure_installed();
    }

    #[cfg(not(test))]
    fn ensure_installed() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongPtrW, GWLP_WNDPROC, GWL_STYLE, WS_SIZEBOX,
        };
        if SUBCLASSED_HWND.load(Ordering::Acquire) != 0 {
            return;
        }
        let hwnd = crate::ui::tray::get_main_hwnd();
        if hwnd == 0 {
            return;
        }
        unsafe {
            let style = GetWindowLongW(hwnd as HWND, GWL_STYLE);
            if (style & WS_SIZEBOX as i32) == 0 {
                return;
            }
            let prev = SetWindowLongPtrW(
                hwnd as HWND,
                GWLP_WNDPROC,
                eclipse_resize_wndproc as *const () as isize,
            );
            if prev != 0 {
                ORIG_WNDPROC.store(prev, Ordering::Release);
                SUBCLASSED_HWND.store(hwnd, Ordering::Release);
            }
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    unsafe extern "system" fn eclipse_resize_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let orig = ORIG_WNDPROC.load(Ordering::Acquire);
        let hit = if orig != 0 {
            let orig_proc: WNDPROC = std::mem::transmute::<isize, WNDPROC>(orig);
            CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        };

        if msg == WM_NCHITTEST
            && matches!(hit as u32, HTCLIENT | HTBORDER | HTCAPTION)
            && hwnd == SUBCLASSED_HWND.load(Ordering::Acquire)
            && !RESIZE_SUPPRESSED.load(Ordering::Relaxed)
            && IsZoomed(hwnd) == 0
        {
            let mut wr = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut wr) != 0 {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let scale = f32::from_bits(DPI_SCALE_BITS.load(Ordering::Relaxed));
                let dir = match OVERLAY_RECTS.try_lock() {
                    Ok(overlays) => hit_test_window_rect(
                        wr.left, wr.top, wr.right, wr.bottom, x, y, scale, &overlays,
                    ),
                    Err(_) => hit_test_window_rect(
                        wr.left, wr.top, wr.right, wr.bottom, x, y, scale, &[],
                    ),
                };
                if let Some(dir) = dir {
                    return match dir {
                        ResizeDirection::North => HTTOP,
                        ResizeDirection::South => HTBOTTOM,
                        ResizeDirection::West => HTLEFT,
                        ResizeDirection::East => HTRIGHT,
                        ResizeDirection::NorthWest => HTTOPLEFT,
                        ResizeDirection::NorthEast => HTTOPRIGHT,
                        ResizeDirection::SouthWest => HTBOTTOMLEFT,
                        ResizeDirection::SouthEast => HTBOTTOMRIGHT,
                    } as LRESULT;
                }
            }
        }

        hit
    }
}

static BOOTED_IN_FULLSCREEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Records whether the app started in persisted borderless fullscreen (so winit lacks saved bounds).
pub fn mark_booted_in_fullscreen(booted_fullscreen: bool) {
    BOOTED_IN_FULLSCREEN.store(booted_fullscreen, std::sync::atomic::Ordering::Release);
}

/// Exits fullscreen back to a resizable windowed frame, restoring default bounds if booted fullscreen.
pub fn exit_fullscreen_to_windowed(ctx: &Context) {
    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
    if BOOTED_IN_FULLSCREEN.swap(false, std::sync::atomic::Ordering::AcqRel) {
        let default_size = vec2(1150.0, 720.0);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(default_size));
        if let Some(m) = ctx.input(|i| i.viewport().monitor_size) {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(
                ((m.x - default_size.x) * 0.5).max(32.0),
                ((m.y - default_size.y) * 0.5).max(32.0),
            )));
        }
    }
}

/// Zero-Area pure pointer frameless window resize handler.
/// Keeps native Win32 `WM_NCHITTEST` synchronized and also dispatches `ViewportCommand::BeginResize`
/// before panels or titlebar drag run, skipping maximized/fullscreen states, full-screen modals,
/// or overlays at `pos`.
pub fn handle_frameless_resize(
    ctx: &Context,
    is_fullscreen: bool,
    has_fullscreen_modal: bool,
) -> FramelessResizeState {
    let suppressed =
        is_window_maximized_or_fullscreen(ctx, is_fullscreen) || has_fullscreen_modal;
    #[cfg(windows)]
    win32_resize::sync_state(ctx, suppressed);

    if suppressed {
        return FramelessResizeState::default();
    }

    let screen = ctx.screen_rect();
    if screen.width() < 30.0_f32 || screen.height() < 30.0_f32 {
        return FramelessResizeState::default();
    }

    let pointer_pos = ctx.input(|i| {
        i.pointer.hover_pos().or_else(|| {
            if i.pointer.primary_pressed() || i.pointer.primary_down() {
                i.pointer.interact_pos().or_else(|| i.pointer.latest_pos())
            } else {
                i.pointer
                    .latest_pos()
                    .filter(|p| screen.expand(BOUNDARY_TOLERANCE).contains(*p))
            }
        })
    });

    let Some(pos) = pointer_pos else {
        return FramelessResizeState::default();
    };

    if pointer_covered_by_overlay(ctx, pos) {
        return FramelessResizeState::default();
    }

    let mut state = FramelessResizeState::default();
    if let Some((strip_rect, dir, cursor)) = detect_resize_zone(screen, pos) {
        state.active_resize_cursor = Some(cursor);
        state.active_strip = Some((strip_rect, dir, cursor));

        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
            state.resize_claimed_pointer = true;
        }

        ctx.set_cursor_icon(cursor);
    }

    state
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, CentralPanel, Event, PointerButton, RawInput, Rect};

    fn run_resize_click(
        ctx: &Context,
        screen: Rect,
        pos: Pos2,
        with_central_panel: bool,
    ) -> (FramelessResizeState, egui::FullOutput) {
        let mut raw_input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        raw_input.events.push(Event::PointerMoved(pos));
        raw_input.events.push(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });

        let mut captured_state = FramelessResizeState::default();
        let out = ctx.run(raw_input, |ctx| {
            captured_state = handle_frameless_resize(ctx, false, false);
            if with_central_panel {
                CentralPanel::default().show(ctx, |ui| {
                    ui.label("Body content");
                });
            }
            if let Some(cursor) = captured_state.active_resize_cursor {
                ctx.set_cursor_icon(cursor);
            }
        });
        (captured_state, out)
    }

    fn has_begin_resize(out: &egui::FullOutput, expected: ResizeDirection) -> bool {
        out.viewport_output.values().any(|vp| {
            vp.commands
                .iter()
                .any(|cmd| matches!(cmd, ViewportCommand::BeginResize(d) if *d == expected))
        })
    }

    fn has_any_begin_resize(out: &egui::FullOutput) -> bool {
        out.viewport_output.values().any(|vp| {
            vp.commands
                .iter()
                .any(|cmd| matches!(cmd, ViewportCommand::BeginResize(_)))
        })
    }

    #[test]
    fn test_all_eight_resize_zones_and_corner_priority() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));

        let cases = [
            // All 4 corners (including overlap area inside 14x14 where edge bands would meet)
            (pos2(2.0, 2.0), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
            (pos2(8.0, 3.0), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
            (pos2(12.0, 12.0), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
            (pos2(998.0, 2.0), ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
            (pos2(992.0, 3.0), ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
            (pos2(2.0, 698.0), ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
            (pos2(8.0, 697.0), ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
            (pos2(998.0, 698.0), ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
            (pos2(992.0, 697.0), ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
            // All 4 edges (8px thick)
            (pos2(500.0, 5.0), ResizeDirection::North, CursorIcon::ResizeVertical),
            (pos2(500.0, 7.0), ResizeDirection::North, CursorIcon::ResizeVertical),
            (pos2(500.0, 695.0), ResizeDirection::South, CursorIcon::ResizeVertical),
            (pos2(5.0, 350.0), ResizeDirection::West, CursorIcon::ResizeHorizontal),
            (pos2(995.0, 350.0), ResizeDirection::East, CursorIcon::ResizeHorizontal),
        ];

        for (pt, expected_dir, expected_cursor) in cases {
            let hit = detect_resize_zone(screen, pt);
            let (_, dir, cur) = hit.unwrap_or_else(|| panic!("Expected resize zone at {:?}", pt));
            assert_eq!(dir, expected_dir, "Direction mismatch at {:?}", pt);
            assert_eq!(cur, expected_cursor, "Cursor mismatch at {:?}", pt);
        }
    }

    #[test]
    fn test_boundary_tolerance_and_interior_non_match() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));

        // Exact outer boundary & fractional tolerance inside BOUNDARY_TOLERANCE
        assert_eq!(detect_resize_zone(screen, pos2(0.0, 350.0)).unwrap().1, ResizeDirection::West);
        assert_eq!(detect_resize_zone(screen, pos2(-0.5, 350.0)).unwrap().1, ResizeDirection::West);
        assert_eq!(detect_resize_zone(screen, pos2(1000.0, 350.0)).unwrap().1, ResizeDirection::East);
        assert_eq!(detect_resize_zone(screen, pos2(500.0, 700.5)).unwrap().1, ResizeDirection::South);

        // Interior & titlebar control coordinates must not match
        for pt in [
            pos2(500.0, 350.0),
            pos2(50.0, 50.0),
            pos2(500.0, 9.0),   // just inside 8px top edge
            pos2(970.0, 15.0),  // close button area
            pos2(950.0, 10.0),  // window controls area
            pos2(-10.0, 350.0), // outside tolerance
            pos2(1020.0, 350.0),
        ] {
            assert!(detect_resize_zone(screen, pt).is_none(), "Point {:?} must not hit resize", pt);
        }
    }

    #[test]
    fn test_handle_frameless_resize_all_directions_over_panels() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
        let cases = [
            (pos2(4.0, 4.0), ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
            (pos2(996.0, 4.0), ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
            (pos2(4.0, 696.0), ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
            (pos2(996.0, 696.0), ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
            (pos2(500.0, 4.0), ResizeDirection::North, CursorIcon::ResizeVertical),
            (pos2(500.0, 696.0), ResizeDirection::South, CursorIcon::ResizeVertical),
            (pos2(3.0, 350.0), ResizeDirection::West, CursorIcon::ResizeHorizontal),
            (pos2(997.0, 350.0), ResizeDirection::East, CursorIcon::ResizeHorizontal),
        ];

        for (pt, expected_dir, expected_cursor) in cases {
            let ctx = Context::default();
            let (state, out) = run_resize_click(&ctx, screen, pt, true);
            assert!(state.is_resizing(), "Must be resizing at {:?}", pt);
            assert!(state.resize_claimed_pointer);
            assert_eq!(out.platform_output.cursor_icon, expected_cursor);
            assert!(
                has_begin_resize(&out, expected_dir),
                "Missing BeginResize({:?}) at {:?}",
                expected_dir,
                pt
            );
        }
    }

    #[test]
    fn test_suppressed_when_maximized_or_fullscreen() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
        let edge = pos2(3.0, 350.0);

        for (maximized, vp_fullscreen, app_fullscreen) in [
            (Some(true), None, false),
            (None, Some(true), false),
            (None, None, true),
        ] {
            let ctx = Context::default();
            let mut raw_input = RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let vp = raw_input.viewports.entry(egui::ViewportId::ROOT).or_default();
            vp.maximized = maximized;
            vp.fullscreen = vp_fullscreen;
            raw_input.events.push(Event::PointerMoved(edge));
            raw_input.events.push(Event::PointerButton {
                pos: edge,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            });

            let out = ctx.run(raw_input, |ctx| {
                let state = handle_frameless_resize(ctx, app_fullscreen, false);
                assert!(!state.is_resizing());
            });
            assert!(!has_any_begin_resize(&out));
        }
    }

    #[test]
    fn test_foreground_overlay_only_blocks_covered_edge() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));

        // Run 2 warm-up frames so egui's Area sizing pass settles at (700..1000, 40..540)
        for _ in 0..2 {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::Area::new(egui::Id::new("test_right_popover"))
                        .order(Order::Foreground)
                        .fixed_pos(pos2(700.0, 40.0))
                        .show(ctx, |ui| {
                            ui.allocate_exact_size(vec2(300.0, 500.0), egui::Sense::click());
                        });
                },
            );
        }

        // Pointer on covered East edge (x=997, y=200) is suppressed
        let mut covered_input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        covered_input.events.push(Event::PointerMoved(pos2(997.0, 200.0)));
        covered_input.events.push(Event::PointerButton {
            pos: pos2(997.0, 200.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let out_covered = ctx.run(covered_input, |ctx| {
            let state = handle_frameless_resize(ctx, false, false);
            assert!(!state.is_resizing(), "Covered East edge should be suppressed");
        });
        assert!(!has_any_begin_resize(&out_covered));

        // After the popover was not rendered in the previous frame, East edge resizes again,
        // and open edges remain resizable while a popover is open on the opposite side.
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::Area::new(egui::Id::new("test_right_popover"))
                    .order(Order::Foreground)
                    .fixed_pos(pos2(700.0, 40.0))
                    .show(ctx, |ui| {
                        ui.allocate_exact_size(vec2(300.0, 500.0), egui::Sense::click());
                    });
            },
        );
        let mut open_edge_input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        open_edge_input.events.push(Event::PointerMoved(pos2(3.0, 350.0)));
        open_edge_input.events.push(Event::PointerButton {
            pos: pos2(3.0, 350.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let out_open = ctx.run(open_edge_input, |ctx| {
            let state = handle_frameless_resize(ctx, false, false);
            assert!(state.is_resizing(), "Uncovered West edge must remain resizable");
        });
        assert!(has_begin_resize(&out_open, ResizeDirection::West));

        // Now popover was omitted on the last pass, so East edge is unblocked again.
        let mut unblocked_east = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        unblocked_east.events.push(Event::PointerMoved(pos2(997.0, 200.0)));
        unblocked_east.events.push(Event::PointerButton {
            pos: pos2(997.0, 200.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let out_east = ctx.run(unblocked_east, |ctx| {
            let state = handle_frameless_resize(ctx, false, false);
            assert!(state.is_resizing(), "Closed popover must not block East edge");
        });
        assert!(has_begin_resize(&out_east, ResizeDirection::East));
    }

    #[test]
    fn test_titlebar_drag_rect_reserves_top_and_corners_when_windowed() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
        let raw_titlebar = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 36.0));

        let windowed = titlebar_drag_rect(raw_titlebar, screen, true);
        assert_eq!(windowed.min.y, EDGE_MARGIN);
        assert_eq!(windowed.min.x, CORNER_MARGIN);
        assert_eq!(windowed.max.x, 1000.0 - CORNER_MARGIN);
        assert_eq!(windowed.max.y, 36.0);
        // Top 8px strip & 14x14 corners must fall outside the drag rect
        assert!(!windowed.contains(pos2(500.0, 2.0)));
        assert!(!windowed.contains(pos2(500.0, 7.0)));
        assert!(!windowed.contains(pos2(5.0, 5.0)));
        assert!(!windowed.contains(pos2(12.0, 12.0)));
        assert!(!windowed.contains(pos2(995.0, 5.0)));
        // Empty titlebar area below top strip remains draggable
        assert!(windowed.contains(pos2(500.0, 20.0)));

        let maximized = titlebar_drag_rect(raw_titlebar, screen, false);
        assert_eq!(maximized, raw_titlebar);
    }

    #[test]
    fn test_hit_test_window_rect_scales_monitors_and_overlays() {
        // 1.0x scale on primary monitor (0..1150, 0..720)
        for (pt, expected) in [
            ((2, 2), ResizeDirection::NorthWest),
            ((1145, 5), ResizeDirection::NorthEast),
            ((4, 715), ResizeDirection::SouthWest),
            ((1144, 714), ResizeDirection::SouthEast),
            ((575, 3), ResizeDirection::North),
            ((575, 716), ResizeDirection::South),
            ((3, 360), ResizeDirection::West),
            ((1147, 360), ResizeDirection::East),
        ] {
            assert_eq!(
                hit_test_window_rect(0, 0, 1150, 720, pt.0, pt.1, 1.0, &[]),
                Some(expected),
                "Expected {:?} at {:?}",
                expected,
                pt
            );
        }
        assert_eq!(hit_test_window_rect(0, 0, 1150, 720, 500, 300, 1.0, &[]), None);

        // 1.25x & 1.5x DPI scaling (at 1.5x, edge is 9px and corner is 18px physical)
        assert_eq!(
            hit_test_window_rect(0, 0, 1500, 900, 750, 8, 1.25, &[]),
            Some(ResizeDirection::North)
        );
        assert_eq!(
            hit_test_window_rect(0, 0, 1500, 900, 1485, 14, 1.5, &[]),
            Some(ResizeDirection::NorthEast)
        );

        // Negative secondary monitor coordinates
        assert_eq!(
            hit_test_window_rect(-1920, -1080, -770, -360, -1917, -720, 1.0, &[]),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            hit_test_window_rect(-1920, -1080, -770, -360, -774, -1075, 1.0, &[]),
            Some(ResizeDirection::NorthEast)
        );

        // Open logical overlay covering East edge blocks East only, keeping West active
        let overlays = [[800.0, 40.0, 1150.0, 600.0]];
        assert_eq!(
            hit_test_window_rect(0, 0, 1150, 720, 1147, 250, 1.0, &overlays),
            None
        );
        assert_eq!(
            hit_test_window_rect(0, 0, 1150, 720, 3, 250, 1.0, &overlays),
            Some(ResizeDirection::West)
        );
    }

    #[test]
    fn test_end_of_frame_cursor_override_survives_panel_reset() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
        let right_edge = pos2(997.0, 350.0);
        let mut raw_input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        raw_input.events.push(Event::PointerMoved(right_edge));

        let out = ctx.run(raw_input, |ctx| {
            let state = handle_frameless_resize(ctx, false, false);
            CentralPanel::default().show(ctx, |ui| {
                ui.ctx().set_cursor_icon(CursorIcon::Default);
                let _ = ui.allocate_rect(screen, egui::Sense::hover());
            });
            if let Some(cursor) = state.active_resize_cursor {
                ctx.output_mut(|o| o.cursor_icon = cursor);
            }
        });

        assert_eq!(out.platform_output.cursor_icon, CursorIcon::ResizeHorizontal);
    }

    #[test]
    fn test_exit_fullscreen_to_windowed_restores_size_once() {
        let ctx = Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1200.0));
        mark_booted_in_fullscreen(true);

        let out1 = ctx.run(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                exit_fullscreen_to_windowed(ctx);
            },
        );
        let cmds1 = &out1.viewport_output.values().next().unwrap().commands;
        assert!(cmds1.iter().any(|c| matches!(c, ViewportCommand::Fullscreen(false))));
        assert!(cmds1
            .iter()
            .any(|c| matches!(c, ViewportCommand::InnerSize(s) if *s == vec2(1150.0, 720.0))));

        let out2 = ctx.run(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                exit_fullscreen_to_windowed(ctx);
            },
        );
        let cmds2 = &out2.viewport_output.values().next().unwrap().commands;
        assert!(cmds2.iter().any(|c| matches!(c, ViewportCommand::Fullscreen(false))));
        assert!(!cmds2.iter().any(|c| matches!(c, ViewportCommand::InnerSize(_))));
    }
}
