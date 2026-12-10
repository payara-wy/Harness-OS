//! Four-Page 21/21 Component Liquid Glass Showcase & Deterministic Motion Bench (1440×900, Zero Overlap)
//!
//! 1:1 Parity Showcase for `https://liquidglass.onemorethink.dev/docs` (`bilalgursen/liquid-glass` v3.2)
//! on native Wayland (`z_glass_shell_v1` v3) + Vulkan 1.3.

use harness_glass_kit::{
    AccordionVariant, ActionPhase, ButtonGroupEntry, ButtonVariant, CardPreset, CheckboxShape,
    ControlSize, DateReelMode, DropdownItem, DropdownOpening, GlassAccordion, GlassActionButton,
    GlassBadge, GlassButton, GlassButtonGroup, GlassCard, GlassCheckbox, GlassDateReel,
    GlassDialog, GlassDropdownMenu, GlassFrameBuilder, GlassGather, GlassInput, GlassMenu,
    GlassPopover, GlassSearch, GlassSelect, GlassSlideToConfirm, GlassSlider, GlassSweep,
    GlassSwitch, GlassTabs, GlassTempo, GlassToast, GlassToaster, IconKind, IconPosition,
    InputAdornment, KitPainter, LabelSide, MenuEntry, Orientation, PopoverAction, PopupFrom,
    PopupSide, RectF, SearchLayer, SelectOption, SweepOrigin, SweepPalettePreset, TabOption,
    ToastKind,
};
use tiny_skia::{Color, GradientStop, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryPage {
    Controls,
    Overlays,
    Surfaces,
    Sweep,
}

impl GalleryPage {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "overlays" | "menus" | "2" => Self::Overlays,
            "surfaces" | "cards" | "3" => Self::Surfaces,
            "sweep" | "wave" | "gather" | "4" => Self::Sweep,
            _ => Self::Controls,
        }
    }
}

pub struct GalleryConfig {
    pub page: GalleryPage,
    pub anim_t: f32,
    pub sweep_origin: SweepOrigin,
    pub sweep_palette: SweepPalettePreset,
    pub sweep_progress: f32,
    pub sweep_dusk: f32,
    pub gather_mode: bool,
}

impl Default for GalleryConfig {
    fn default() -> Self {
        Self {
            page: GalleryPage::Controls,
            anim_t: 0.45,
            sweep_origin: SweepOrigin::Top,
            sweep_palette: SweepPalettePreset::GlacierCyan,
            sweep_progress: 0.46,
            sweep_dusk: 0.0,
            gather_mode: false,
        }
    }
}

/// Top navigation bar hit rects (for interactive pointer page switching)
pub fn page_nav_rects() -> [(GalleryPage, RectF, &'static str); 4] {
    [
        (GalleryPage::Controls, RectF::new(864.0, 24.0, 126.0, 34.0), "1 Controls (9)"),
        (GalleryPage::Overlays, RectF::new(1000.0, 24.0, 126.0, 34.0), "2 Overlays (7)"),
        (GalleryPage::Surfaces, RectF::new(1136.0, 24.0, 126.0, 34.0), "3 Surfaces (4)"),
        (GalleryPage::Sweep, RectF::new(1272.0, 24.0, 132.0, 34.0), "4 Sweep & Gather"),
    ]
}

fn draw_section_card_bg(frame: &mut GlassFrameBuilder, rect: RectF, title: &str, subtitle: &str) {
    let light = frame.palette.is_light();
    let card_bg = if light {
        Color::from_rgba8(255, 255, 255, 132)
    } else {
        Color::from_rgba8(20, 28, 44, 148)
    };
    let border = if light {
        Color::from_rgba8(15, 23, 42, 22)
    } else {
        Color::from_rgba8(255, 255, 255, 26)
    };
    KitPainter::fill_rounded_rect(frame.underlay, rect, 22.0, card_bg);
    KitPainter::stroke_rounded_rect(frame.underlay, rect, 22.0, 1.0, border);

    frame.painter.draw_text_left(
        frame.overlay,
        title,
        rect.x + 18.0,
        rect.y + 13.0,
        rect.w - 36.0,
        13.5,
        true,
        frame.palette.ink_primary,
    );
    frame.painter.draw_text_left(
        frame.overlay,
        subtitle,
        rect.x + 18.0,
        rect.y + 31.0,
        rect.w - 36.0,
        11.0,
        false,
        frame.palette.ink_muted,
    );
}

fn draw_header(frame: &mut GlassFrameBuilder, cfg: &GalleryConfig) {
    frame.painter.draw_text_left(
        frame.overlay,
        "LIQUID GLASS KIT — 21/21 COMPONENTS (WAYLAND + VULKAN 1.3)",
        36.0,
        20.0,
        800.0,
        16.0,
        true,
        frame.palette.ink_primary,
    );
    frame.painter.draw_text_left(
        frame.overlay,
        "1:1 Parity · SF Pro Text/Display · z_glass_shell_v1 v3 · 256B std430 SDF Metaballs · 13-Tap Compute Mip · Dual Surface",
        36.0,
        43.0,
        810.0,
        11.5,
        false,
        frame.palette.ink_secondary,
    );

    for (page, rect, label) in page_nav_rects() {
        let active = page == cfg.page;
        let btn = if active {
            GlassButton::tinted(label, rect, ControlSize::Sm, frame.palette.accent_blue)
        } else {
            GlassButton::clear(label, rect, ControlSize::Sm, 0.14)
        };
        btn.render(frame);
    }
}

/// Layer 3（Transient Layer · 瞬态层）状态：光标、临时提示、拖动预览、过渡特效
#[derive(Debug, Clone, Default)]
pub struct TransientOverlayState {
    pub cursor_visible: bool,
    pub cursor_pos: (f32, f32),
    pub tooltip: Option<String>,
    pub drag_preview: Option<(RectF, String)>,
    pub transition_alpha: f32,
}

#[cfg(test)]
pub fn render_gallery_page_all_three(
    frame: &mut GlassFrameBuilder,
    cfg: &GalleryConfig,
    transient: &TransientOverlayState,
) {
    render_gallery_page_static(frame, cfg);
    let _ = render_gallery_page_dynamic(frame, cfg);
    let _ = render_gallery_page_transient(frame, transient);
}

/// Layer 1（Static Layer · 静态层）：背景、固定面板、静态装饰、固定文字
pub fn render_gallery_page_static(frame: &mut GlassFrameBuilder, cfg: &GalleryConfig) {
    draw_header(frame, cfg);
    match cfg.page {
        GalleryPage::Controls => render_page_controls_static(frame),
        GalleryPage::Overlays => render_page_overlays_static(frame),
        GalleryPage::Surfaces => render_page_surfaces_static(frame),
        GalleryPage::Sweep => render_page_sweep_static(frame, cfg),
    }
}

/// Layer 2（Dynamic Layer · 动态层）：Sweep、波纹、悬停、按压、滚动和弹簧动画
pub fn render_gallery_page_dynamic(frame: &mut GlassFrameBuilder, cfg: &GalleryConfig) -> Vec<RectF> {
    match cfg.page {
        GalleryPage::Controls => render_page_controls_dynamic(frame, cfg.anim_t),
        GalleryPage::Overlays => render_page_overlays_dynamic(frame, cfg.anim_t),
        GalleryPage::Surfaces => render_page_surfaces_dynamic(frame, cfg.anim_t),
        GalleryPage::Sweep => render_page_sweep_dynamic(frame, cfg),
    }
}

/// Layer 3（Transient Layer · 瞬态层）：光标、临时提示、拖动预览、过渡特效（严格绘制于动态层之上）
pub fn render_gallery_page_transient(
    frame: &mut GlassFrameBuilder,
    tr: &TransientOverlayState,
) -> Vec<RectF> {
    let mut dirty = Vec::new();
    let light = frame.palette.is_light();

    // 1. 拖动预览胶囊（独立浮于动态层与静态层之上）
    if let Some((rect, label)) = &tr.drag_preview {
        let preview_bg = if light {
            Color::from_rgba8(255, 255, 255, 215)
        } else {
            Color::from_rgba8(28, 38, 56, 224)
        };
        let border = if light {
            Color::from_rgba8(14, 165, 233, 210)
        } else {
            Color::from_rgba8(56, 189, 248, 225)
        };
        KitPainter::fill_rounded_rect(frame.overlay, *rect, rect.h * 0.45, preview_bg);
        KitPainter::stroke_rounded_rect(frame.overlay, *rect, rect.h * 0.45, 1.5, border);
        frame.painter.draw_text_centered(
            frame.overlay,
            label,
            *rect,
            12.0,
            true,
            frame.palette.ink_primary,
        );
        dirty.push(RectF::new(
            rect.x - 4.0,
            rect.y - 4.0,
            rect.w + 8.0,
            rect.h + 8.0,
        ));
    }

    // 2. 光标与随动临时提示 Tooltip
    if tr.cursor_visible {
        let (cx, cy) = tr.cursor_pos;
        let outer_halo = if light {
            Color::from_rgba8(14, 165, 233, 72)
        } else {
            Color::from_rgba8(56, 189, 248, 92)
        };
        let core_col = if light {
            Color::from_rgba8(15, 23, 42, 235)
        } else {
            Color::from_rgba8(248, 250, 252, 242)
        };
        KitPainter::fill_circle(frame.overlay, cx, cy, 13.0, outer_halo);
        KitPainter::stroke_rounded_rect(
            frame.overlay,
            RectF::new(cx - 10.0, cy - 10.0, 20.0, 20.0),
            10.0,
            1.5,
            Color::from_rgba8(56, 189, 248, 225),
        );
        KitPainter::fill_circle(frame.overlay, cx, cy, 3.2, core_col);
        dirty.push(RectF::new(cx - 16.0, cy - 16.0, 32.0, 32.0));

        if let Some(tip) = &tr.tooltip {
            let tw = (frame.painter.measure_text_width(tip, 11.5, true) + 22.0).clamp(80.0, 360.0);
            let th = 26.0;
            let tx = (cx + 18.0).min(1440.0 - tw - 12.0).max(12.0);
            let ty = (cy - 34.0).max(12.0);
            let tip_rect = RectF::new(tx, ty, tw, th);
            let tip_bg = if light {
                Color::from_rgba8(15, 23, 42, 220)
            } else {
                Color::from_rgba8(241, 245, 249, 228)
            };
            let tip_ink = if light {
                Color::from_rgba8(248, 250, 252, 255)
            } else {
                Color::from_rgba8(15, 23, 42, 255)
            };
            KitPainter::fill_rounded_rect(frame.overlay, tip_rect, 13.0, tip_bg);
            frame
                .painter
                .draw_text_centered(frame.overlay, tip, tip_rect, 11.5, true, tip_ink);
            dirty.push(RectF::new(tx - 4.0, ty - 4.0, tw + 8.0, th + 8.0));
        }
    }

    // 3. 过渡特效微章（如页面切换过渡或脉冲提示）
    if tr.transition_alpha > 0.01 {
        let a = (tr.transition_alpha.clamp(0.0, 1.0) * 210.0).round() as u8;
        let badge = RectF::new(1248.0, 846.0, 156.0, 24.0);
        KitPainter::fill_rounded_rect(
            frame.overlay,
            badge,
            12.0,
            Color::from_rgba8(56, 189, 248, a),
        );
        frame.painter.draw_text_centered(
            frame.overlay,
            "Transient Transition",
            badge,
            10.5,
            true,
            Color::from_rgba8(255, 255, 255, a),
        );
        dirty.push(RectF::new(
            badge.x - 4.0,
            badge.y - 4.0,
            badge.w + 8.0,
            badge.h + 8.0,
        ));
    }

    dirty
}

/// Page 1 静态层：Components #1..#6, #8..#10（静息/背景/渐变/静态控件，配合 RetainedLayerCache 仅构建一次）
fn render_page_controls_static(frame: &mut GlassFrameBuilder) {
    // --- Card 1: #1 GlassButton ---
    let c1 = RectF::new(36.0, 76.0, 670.0, 260.0);
    draw_section_card_bg(
        frame,
        c1,
        "#1 GlassButton — Tint 0→1 · Square · Auto-Contrast · Press Light · Cohesion",
        "Coral #FF6B35 calibration discs prove optical refraction; light tints auto-switch ink; Cohesion conducts press light",
    );

    let tints = [0.0f32, 0.25, 0.50, 0.75, 1.0];
    for (i, &alpha) in tints.iter().enumerate() {
        let bx = c1.x + 22.0 + i as f32 * 126.0;
        let by = c1.y + 62.0;
        let rect = RectF::new(bx, by, 112.0, 40.0);
        let (cx, cy) = rect.center();
        KitPainter::fill_circle(
            frame.underlay,
            cx,
            cy,
            25.0,
            Color::from_rgba8(255, 107, 53, 245),
        );
        let btn = GlassButton::clear(format!("Tint {alpha:.2}"), rect, ControlSize::Md, alpha);
        btn.render(frame);
    }

    // Row 2: Clear Play (Start icon) / Square Corners (End icon) / Tinted Blue / Light Mint Tint (auto dark ink) / Pressed glow
    let play = GlassButton::clear(
        "Play",
        RectF::new(c1.x + 22.0, c1.y + 122.0, 102.0, 42.0),
        ControlSize::Md,
        0.08,
    )
    .with_icon(IconKind::Play);
    play.render(frame);

    let square = GlassButton::clear(
        "Next",
        RectF::new(c1.x + 136.0, c1.y + 122.0, 112.0, 42.0),
        ControlSize::Md,
        0.12,
    )
    .with_icon(IconKind::ArrowRight)
    .with_icon_position(IconPosition::End)
    .with_corner_radius(10.0);
    square.render(frame);

    let blue = GlassButton::tinted(
        "Save",
        RectF::new(c1.x + 260.0, c1.y + 122.0, 104.0, 42.0),
        ControlSize::Md,
        frame.palette.accent_blue,
    );
    blue.render(frame);

    let light_mint = GlassButton::tinted(
        "Auto Ink",
        RectF::new(c1.x + 376.0, c1.y + 122.0, 116.0, 42.0),
        ControlSize::Md,
        [0.70, 0.96, 0.78],
    );
    light_mint.render(frame);

    let mut pressed = GlassButton::clear(
        "Pressed",
        RectF::new(c1.x + 504.0, c1.y + 122.0, 144.0, 42.0),
        ControlSize::Md,
        0.10,
    )
    .with_icon(IconKind::Sparkles);
    pressed.press_spring.snap(0.95);
    pressed.press_local = (-18.0, -4.0);
    pressed.render(frame);

    // Row 3: Neighbor Cohesion SDF Melt Bridge (with conducted press light) + Rubber-band Pull
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        RectF::new(c1.x + 20.0, c1.y + 198.0, 266.0, 24.0),
        12.0,
        Point::from_xy(c1.x + 20.0, c1.y + 198.0),
        Point::from_xy(c1.x + 286.0, c1.y + 198.0),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(14, 165, 233, 215)),
            GradientStop::new(1.0, Color::from_rgba8(139, 92, 246, 215)),
        ],
    );
    let mut coh_l = GlassButton::clear(
        "Copy",
        RectF::new(c1.x + 28.0, c1.y + 188.0, 112.0, 42.0),
        ControlSize::Md,
        0.08,
    )
    .with_icon(IconKind::Copy);
    coh_l.press_spring.snap(0.85);
    let coh_r = GlassButton::clear(
        "Paste",
        RectF::new(c1.x + 146.0, c1.y + 188.0, 112.0, 42.0),
        ControlSize::Md,
        0.08,
    )
    .with_icon(IconKind::Folder);
    GlassButton::render_cohesion_pair(&coh_l, &coh_r, 24.0, frame);

    frame.painter.draw_text_left(
        frame.overlay,
        "Cohesion conducts press light · Pull stretches",
        c1.x + 398.0,
        c1.y + 202.0,
        262.0,
        11.0,
        false,
        frame.palette.ink_secondary,
    );

    // --- Card 2: #2 GlassActionButton & #3 GlassButtonGroup ---
    let c2 = RectF::new(734.0, 76.0, 670.0, 260.0);
    draw_section_card_bg(
        frame,
        c2,
        "#2 GlassActionButton (Idle/Melt/Done/Error) & #3 GlassButtonGroup (H/V/Reveal)",
        "Droplet glides & melts into pill; Error splits retry droplet; ButtonGroup supports Vertical, Reveal & Text slots",
    );

    let act_idle = GlassActionButton::new(
        "Deploy",
        "Deploying…",
        "Deployed",
        RectF::new(c2.x + 20.0, c2.y + 62.0, 96.0, 38.0),
    );
    act_idle.render(frame);

    let mut act_done = GlassActionButton::new(
        "Deploy",
        "Deploying…",
        "Deployed",
        RectF::new(c2.x + 332.0, c2.y + 62.0, 114.0, 38.0),
    );
    act_done.phase = ActionPhase::Done { elapsed: 0.22 };
    act_done.render(frame);

    let mut act_err = GlassActionButton::new(
        "Deploy",
        "Deploying…",
        "Deployed",
        RectF::new(c2.x + 464.0, c2.y + 62.0, 108.0, 38.0),
    )
    .with_error_label("Retry");
    act_err.phase = ActionPhase::Error { split: 1.0 };
    act_err.render(frame);

    for (lx, cap) in [
        (c2.x + 32.0, "Idle Droplet"),
        (c2.x + 184.0, "SDF Melt Bridge"),
        (c2.x + 344.0, "Done + Burst"),
        (c2.x + 474.0, "Error Split Retry"),
    ] {
        frame.painter.draw_text_left(
            frame.overlay,
            cap,
            lx,
            c2.y + 106.0,
            136.0,
            10.5,
            false,
            frame.palette.ink_muted,
        );
    }

    // #3 ButtonGroup Horizontal (with Reveal + Separator + Text slot + pressed segment)
    let mut bg_h = GlassButtonGroup::from_entries(
        vec![
            ButtonGroupEntry::Item {
                icon: Some(IconKind::Copy),
                label: "Copy".into(),
                reveal_label: Some("Copied!".into()),
                reveal_open: true,
                reveal_progress: 1.0,
                disabled: false,
            },
            ButtonGroupEntry::Separator,
            ButtonGroupEntry::Text {
                icon: None,
                text: "v3.2".into(),
            },
            ButtonGroupEntry::Item {
                icon: Some(IconKind::Share),
                label: "Share".into(),
                reveal_label: None,
                reveal_open: false,
                reveal_progress: 0.0,
                disabled: false,
            },
            ButtonGroupEntry::Item {
                icon: Some(IconKind::Archive),
                label: "Save".into(),
                reveal_label: None,
                reveal_open: false,
                reveal_progress: 0.0,
                disabled: false,
            },
        ],
        RectF::new(c2.x + 20.0, c2.y + 150.0, 488.0, 44.0),
        Orientation::Horizontal,
        ButtonVariant::Clear { tint: 0.14 },
    );
    bg_h.pressed_index = Some(3);
    bg_h.press_spring.snap(0.92);
    bg_h.render(frame);

    frame.painter.draw_text_left(
        frame.overlay,
        "Horizontal: Reveal label · Separator · Text slot · Press light",
        c2.x + 22.0,
        c2.y + 204.0,
        480.0,
        11.0,
        false,
        frame.palette.ink_muted,
    );

    // #3 ButtonGroup Vertical
    let bg_v = GlassButtonGroup::from_entries(
        vec![
            ButtonGroupEntry::Item {
                icon: Some(IconKind::Plus),
                label: "Zoom +".into(),
                reveal_label: None,
                reveal_open: false,
                reveal_progress: 0.0,
                disabled: false,
            },
            ButtonGroupEntry::Separator,
            ButtonGroupEntry::Item {
                icon: Some(IconKind::Minus),
                label: "Zoom -".into(),
                reveal_label: None,
                reveal_open: false,
                reveal_progress: 0.0,
                disabled: false,
            },
            ButtonGroupEntry::Item {
                icon: Some(IconKind::Locate),
                label: "Center".into(),
                reveal_label: None,
                reveal_open: false,
                reveal_progress: 0.0,
                disabled: false,
            },
        ],
        RectF::new(c2.x + 530.0, c2.y + 126.0, 118.0, 118.0),
        Orientation::Vertical,
        ButtonVariant::Clear { tint: 0.16 },
    );
    bg_v.render(frame);

    // --- Row 2: Three Cards (y = 354..616) ---
    // Card A: #4 GlassTabs (H + V + Icons) & #5 GlassBadge (Clear + Colored + dotColor)
    let ca = RectF::new(36.0, 354.0, 442.0, 262.0);
    draw_section_card_bg(
        frame,
        ca,
        "#4 GlassTabs (H/V/Icons) & #5 GlassBadge",
        "Horizontal & Vertical magnifying lenses; Clear + Colored + dotColor Badges",
    );

    let tabs_icons = GlassTabs::from_options(
        vec![
            TabOption::with_icon("Grid", IconKind::Grid),
            TabOption::with_icon("List", IconKind::List),
            TabOption::with_icon("Rows", IconKind::Rows),
        ],
        RectF::new(ca.x + 20.0, ca.y + 62.0, 294.0, 42.0),
        Orientation::Horizontal,
        0,
    );
    tabs_icons.render(frame);

    frame.painter.draw_text_left(
        frame.overlay,
        "Mid-travel crystal lens (0.08x mag + stretch)",
        ca.x + 22.0,
        ca.y + 170.0,
        294.0,
        10.5,
        false,
        frame.palette.ink_muted,
    );

    // Vertical GlassTabs
    let mut tabs_v = GlassTabs::from_options(
        vec![
            TabOption::text("Day"),
            TabOption::text("Week"),
            TabOption::text("Year"),
        ],
        RectF::new(ca.x + 328.0, ca.y + 62.0, 94.0, 120.0),
        Orientation::Vertical,
        1,
    );
    tabs_v.press_spring.snap(0.85);
    tabs_v.render(frame);

    // Card B: #6 GlassSlideToConfirm (Fill / Bare+Mirror / Pending / Success) & #10 GlassCheckbox (Rounded / Circle)
    let cb = RectF::new(498.0, 354.0, 444.0, 262.0);
    draw_section_card_bg(
        frame,
        cb,
        "#6 GlassSlideToConfirm & #10 GlassCheckbox",
        "Shimmer, Bare+Mirror, Pending ring, Done; Rounded & Circle",
    );

    // Bare + Mirror track over full-height gradient pill (eliminates grey top/bottom shelf inside the thumb)
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        RectF::new(cb.x + 20.0, cb.y + 106.0, 404.0, 40.0),
        20.0,
        Point::from_xy(cb.x + 20.0, cb.y + 106.0),
        Point::from_xy(cb.x + 424.0, cb.y + 106.0),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(56, 189, 248, 225)),
            GradientStop::new(0.5, Color::from_rgba8(168, 85, 247, 225)),
            GradientStop::new(1.0, Color::from_rgba8(249, 115, 22, 225)),
        ],
    );

    let mut s4_done = GlassSlideToConfirm::new(
        "Confirmed",
        RectF::new(cb.x + 230.0, cb.y + 156.0, 194.0, 38.0),
    );
    s4_done.set_progress(1.0, false);
    s4_done.render(frame);

    // #10 GlassCheckbox (Rounded Sm/Md + Circle Indigo + Pressed Circle)
    let chk1 = GlassCheckbox::new((cb.x + 22.0, cb.y + 216.0), ControlSize::Sm, "Sm", true);
    chk1.render(frame);
    let chk2 = GlassCheckbox::new((cb.x + 98.0, cb.y + 214.0), ControlSize::Md, "Rounded", true);
    chk2.render(frame);
    let chk3 = GlassCheckbox::new((cb.x + 212.0, cb.y + 212.0), ControlSize::Lg, "Circle", true)
        .with_shape(CheckboxShape::Circle)
        .with_color(frame.palette.accent_indigo);
    chk3.render(frame);
    let mut chk4 = GlassCheckbox::new((cb.x + 324.0, cb.y + 212.0), ControlSize::Lg, "Held", true)
        .with_shape(CheckboxShape::Circle)
        .with_color(frame.palette.accent_orange);
    chk4.press_spring.snap(0.88);
    chk4.render(frame);

    // Card C: #8 GlassSlider (Label+Value+Moon/Sun Icons + Range) & #9 GlassSwitch (Colors + Label/Desc)
    let cc = RectF::new(962.0, 354.0, 442.0, 262.0);
    draw_section_card_bg(
        frame,
        cc,
        "#8 GlassSlider / Range & #9 GlassSwitch",
        "Label+Value, Moon/Sun icons, crystal lens & Switch desc",
    );

    let sl_labeled = GlassSlider::single(
        RectF::new(cc.x + 24.0, cc.y + 78.0, 394.0, 26.0),
        0.64,
        frame.palette.accent_blue,
    )
    .with_label("Brightness", true)
    .with_end_icons(IconKind::Moon, IconKind::Sun);
    sl_labeled.render(frame);

    let mut sl_range = GlassSlider::range(
        RectF::new(cc.x + 24.0, cc.y + 156.0, 394.0, 32.0),
        0.22,
        0.78,
        frame.palette.accent_indigo,
    );
    sl_range.press_spring.snap(0.92);
    sl_range.render(frame);

    let sw_off = GlassSwitch::new(RectF::new(cc.x + 24.0, cc.y + 202.0, 62.0, 32.0), false);
    sw_off.render(frame);

    let mut sw_mid = GlassSwitch::new(RectF::new(cc.x + 106.0, cc.y + 202.0, 62.0, 32.0), true);
    sw_mid.travel.value = 0.50;
    sw_mid.press_spring.snap(1.0);
    sw_mid.render(frame);

    let sw_labeled = GlassSwitch::new(RectF::new(cc.x + 190.0, cc.y + 202.0, 62.0, 32.0), true)
        .with_color(frame.palette.accent_indigo)
        .with_label("RGB Dispersion", "Crystal edge", LabelSide::Right);
    sw_labeled.render(frame);

    frame.painter.draw_text_left(
        frame.overlay,
        "Off",
        cc.x + 44.0,
        cc.y + 238.0,
        40.0,
        10.5,
        false,
        frame.palette.ink_muted,
    );
    frame.painter.draw_text_left(
        frame.overlay,
        "Lens",
        cc.x + 123.0,
        cc.y + 238.0,
        50.0,
        10.5,
        true,
        frame.palette.ink_secondary,
    );

    // --- Row 3: Live Optical Refraction & Kinetic Calibration Bench (Static Backdrop) ---
    let strip = RectF::new(36.0, 634.0, 1368.0, 238.0);
    draw_section_card_bg(
        frame,
        strip,
        "Live Optical Refraction & Kinetic Calibration Bench (Driven by --anim-t)",
        "High-contrast Underlay spectrum rail proves real-time edge dispersion, center magnification & SDF melt bridges",
    );

    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        RectF::new(strip.x + 24.0, strip.y + 112.0, strip.w - 48.0, 34.0),
        17.0,
        Point::from_xy(strip.x + 24.0, strip.y + 112.0),
        Point::from_xy(strip.x + strip.w - 24.0, strip.y + 112.0),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(255, 82, 82, 235)),
            GradientStop::new(0.25, Color::from_rgba8(255, 179, 0, 235)),
            GradientStop::new(0.50, Color::from_rgba8(34, 197, 94, 235)),
            GradientStop::new(0.75, Color::from_rgba8(14, 165, 233, 235)),
            GradientStop::new(1.0, Color::from_rgba8(139, 92, 246, 235)),
        ],
    );
    for k in 0..22 {
        let sx = strip.x + 54.0 + k as f32 * 60.0;
        KitPainter::fill_rounded_rect(
            frame.underlay,
            RectF::new(sx, strip.y + 72.0, 8.0, 114.0),
            4.0,
            Color::from_rgba8(15, 23, 42, 46),
        );
    }
}

/// Page 1 动态层：仅绘制随 `t` 变化的液态玻璃交互控件并返回精确脏矩形集合
fn render_page_controls_dynamic(frame: &mut GlassFrameBuilder, t: f32) -> Vec<RectF> {
    let c1 = RectF::new(36.0, 76.0, 670.0, 260.0);
    let c2 = RectF::new(734.0, 76.0, 670.0, 260.0);
    let ca = RectF::new(36.0, 354.0, 442.0, 262.0);
    let cb = RectF::new(498.0, 354.0, 444.0, 262.0);
    let cc = RectF::new(962.0, 354.0, 442.0, 262.0);
    let strip = RectF::new(36.0, 634.0, 1368.0, 238.0);
    let mut dirty = Vec::with_capacity(10);

    let mut pulled = GlassButton::clear(
        "Pull",
        RectF::new(c1.x + 292.0, c1.y + 188.0, 92.0, 42.0),
        ControlSize::Md,
        0.08,
    )
    .with_pull(true);
    pulled.set_drag_delta(16.0 * (t * 2.2).sin().max(0.45), -4.0);
    pulled.render(frame);
    dirty.push(RectF::new(c1.x + 284.0, c1.y + 178.0, 114.0, 62.0));

    let mut act_melt = GlassActionButton::new(
        "Deploy",
        "Deploying…",
        "Deployed",
        RectF::new(c2.x + 178.0, c2.y + 62.0, 96.0, 38.0),
    );
    act_melt.phase = ActionPhase::Melting(0.32 + 0.12 * (t * 2.0).sin());
    act_melt.press_spring.snap(0.80);
    act_melt.render(frame);
    dirty.push(RectF::new(c2.x + 170.0, c2.y + 56.0, 158.0, 50.0));

    let mut tabs_move = GlassTabs::new(
        vec!["Overview".into(), "Optics".into(), "Motion".into()],
        RectF::new(ca.x + 20.0, ca.y + 120.0, 294.0, 42.0),
        1,
    );
    tabs_move.thumb_pos.value = 0.72 + 0.55 * (t * 1.4).sin().abs();
    tabs_move.thumb_pos.velocity = 3.2;
    tabs_move.press_spring.snap(0.95);
    tabs_move.render(frame);
    dirty.push(RectF::new(ca.x + 14.0, ca.y + 112.0, 306.0, 56.0));

    let mut b1 = GlassBadge::new("LIQUID GLASS", RectF::new(ca.x + 20.0, ca.y + 206.0, 122.0, 28.0));
    b1.marquee_offset = t * 44.0;
    b1.render(frame);

    let mut b2 = GlassBadge::colored(
        "VULKAN 1.3",
        RectF::new(ca.x + 156.0, ca.y + 206.0, 122.0, 28.0),
        [0.95, 0.42, 0.14],
        [1.0, 1.0, 1.0],
    )
    .with_dot_rgb([0.99, 0.90, 0.30]);
    b2.marquee_offset = t * 52.0 + 18.0;
    b2.render(frame);

    let mut b3 = GlassBadge::colored(
        "WAYLAND V3",
        RectF::new(ca.x + 292.0, ca.y + 206.0, 126.0, 28.0),
        [0.36, 0.38, 0.94],
        [1.0, 1.0, 1.0],
    )
    .with_dot_rgb([0.35, 0.92, 0.98]);
    b3.marquee_offset = t * 38.0 + 36.0;
    b3.render(frame);
    dirty.push(RectF::new(ca.x + 16.0, ca.y + 202.0, 408.0, 36.0));

    let mut s1 = GlassSlideToConfirm::new(
        "Slide to confirm",
        RectF::new(cb.x + 20.0, cb.y + 56.0, 404.0, 40.0),
    );
    s1.shimmer_phase = (t * 0.8) % 1.0;
    s1.render(frame);

    let mut s2 = GlassSlideToConfirm::new(
        "Bare + mirror drag",
        RectF::new(cb.x + 20.0, cb.y + 106.0, 404.0, 40.0),
    )
    .with_bare_track(true);
    s2.set_progress(0.45 + 0.16 * (t * 1.6).sin(), true);
    s2.press_spring.snap(0.95);
    s2.shimmer_phase = (t * 0.8 + 0.35) % 1.0;
    s2.render(frame);

    let mut s3_pend = GlassSlideToConfirm::new(
        "Working…",
        RectF::new(cb.x + 20.0, cb.y + 156.0, 194.0, 38.0),
    );
    s3_pend.set_pending(t * 2.5);
    s3_pend.render(frame);
    dirty.push(RectF::new(cb.x + 16.0, cb.y + 52.0, 412.0, 98.0));
    dirty.push(RectF::new(cb.x + 16.0, cb.y + 152.0, 202.0, 46.0));

    let mut sl_held = GlassSlider::single(
        RectF::new(cc.x + 24.0, cc.y + 114.0, 394.0, 34.0),
        0.56 + 0.12 * (t * 1.5).sin(),
        frame.palette.accent_orange,
    );
    sl_held.press_spring.snap(1.0);
    sl_held.velocity = 320.0;
    sl_held.render(frame);
    dirty.push(RectF::new(cc.x + 18.0, cc.y + 108.0, 406.0, 46.0));

    let mut k_btn = GlassButton::clear(
        "Crystal XL",
        RectF::new(strip.x + 48.0, strip.y + 98.0, 196.0, 64.0),
        ControlSize::Xl,
        0.04,
    )
    .with_icon(IconKind::Play)
    .with_tempo(GlassTempo::Quick);
    k_btn.hover_wobble.x.value = 1.0 + 0.04 * (t * 3.0).sin();
    k_btn.hover_wobble.y.value = 1.0 + 0.04 * (t * 2.2 - 0.8).sin();
    k_btn.render(frame);

    let mut k_act = GlassActionButton::new(
        "Deploy",
        "Deploying…",
        "Deployed",
        RectF::new(strip.x + 286.0, strip.y + 106.0, 148.0, 48.0),
    );
    k_act.phase = ActionPhase::Pending(t * 2.6);
    k_act.render(frame);

    let mut k_tabs = GlassTabs::new(
        vec!["Prism".into(), "Dome".into(), "Caustic".into()],
        RectF::new(strip.x + 484.0, strip.y + 104.0, 310.0, 50.0),
        1,
    );
    k_tabs.thumb_pos.value = 1.0 + 0.85 * (t * 1.8).sin();
    k_tabs.thumb_pos.velocity = 2.8 * (t * 1.8).cos();
    k_tabs.press_spring.snap(0.95);
    k_tabs.render(frame);

    let mut k_slider = GlassSlider::single(
        RectF::new(strip.x + 834.0, strip.y + 112.0, 260.0, 36.0),
        0.5 + 0.32 * (t * 1.6).sin(),
        frame.palette.accent_blue,
    );
    k_slider.press_spring.snap(1.0);
    k_slider.velocity = 400.0 * (t * 1.6).cos();
    k_slider.render(frame);

    let mut k_sw = GlassSwitch::new(RectF::new(strip.x + 1134.0, strip.y + 110.0, 82.0, 40.0), true);
    k_sw.travel.value = 0.5 + 0.42 * (t * 1.8).sin();
    k_sw.press_spring.snap(0.95);
    k_sw.render(frame);

    let mut k_badge = GlassBadge::new(
        "1:1 PARITY 21/21",
        RectF::new(strip.x + 1236.0, strip.y + 115.0, 108.0, 30.0),
    );
    k_badge.text_rgb = Some([1.0, 1.0, 1.0]);
    k_badge.dot_rgb = Some([0.76, 0.94, 1.0]);
    k_badge.tint = 0.06;
    k_badge.marquee_offset = t * 56.0;
    k_badge.render(frame);

    frame.painter.draw_text_left(
        frame.overlay,
        &format!(
            "Deterministic keyframe: anim_t = {:.2}s  |  Single Instanced Vulkan 1.3 Draw  |  GlassTempo Default & Quick",
            t
        ),
        strip.x + 24.0,
        strip.y + 206.0,
        880.0,
        12.0,
        false,
        frame.palette.ink_secondary,
    );
    dirty.push(RectF::new(strip.x + 36.0, strip.y + 88.0, strip.w - 56.0, 86.0));
    dirty.push(RectF::new(strip.x + 20.0, strip.y + 200.0, 890.0, 24.0));
    dirty
}

/// Page 2 静态层：Components #11..#16, #18（静息控件、背景卡片、渐变与标尺）
fn render_page_overlays_static(frame: &mut GlassFrameBuilder) {
    // --- Top Row (y = 76..464, 4 columns) ---
    // Col 1: #11 GlassSelect (static bg + gradient calibration bar + closed placeholder)
    let c1 = RectF::new(36.0, 76.0, 322.0, 388.0);
    draw_section_card_bg(
        frame,
        c1,
        "#11 GlassSelect",
        "Stretch→Parted neck + recoil, label & disabled item",
    );
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        RectF::new(c1.x + 18.0, c1.y + 172.0, c1.w - 36.0, 28.0),
        14.0,
        Point::from_xy(c1.x + 18.0, c1.y + 172.0),
        Point::from_xy(c1.x + c1.w - 18.0, c1.y + 172.0),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(56, 189, 248, 210)),
            GradientStop::new(1.0, Color::from_rgba8(129, 140, 248, 210)),
        ],
    );

    let sel_closed = GlassSelect::with_options(
        RectF::new(c1.x + 28.0, c1.y + 328.0, 266.0, 38.0),
        vec![SelectOption::new("Default"), SelectOption::new("Quick")],
        None,
        false,
    )
    .with_label("Motion Tempo", "Select a tempo…");
    sel_closed.render(frame);

    // Col 2: #12 GlassDropdownMenu (OverCenter morph + disabled + destructive)
    let c2 = RectF::new(378.0, 76.0, 322.0, 388.0);
    draw_section_card_bg(
        frame,
        c2,
        "#12 GlassDropdownMenu",
        "OverCenter & Stretch + disabled & destructive",
    );
    KitPainter::fill_circle(
        frame.underlay,
        c2.x + 230.0,
        c2.y + 240.0,
        56.0,
        Color::from_rgba8(255, 107, 53, 195),
    );
    let mut dd = GlassDropdownMenu::new(
        "Layer Actions",
        RectF::new(c2.x + 28.0, c2.y + 184.0, 266.0, 38.0),
        vec![
            DropdownItem::new(IconKind::Copy, "Duplicate Layer"),
            DropdownItem::new(IconKind::Share, "Export Spec JSON"),
            DropdownItem::new(IconKind::Archive, "Save Glass Preset"),
            DropdownItem {
                icon: IconKind::Pencil,
                label: "Edit Shader (Locked)".into(),
                destructive: false,
                disabled: true,
                separator_before: false,
            },
            DropdownItem::destructive(IconKind::Trash, "Delete Layer", true),
        ],
        true,
    )
    .with_opening(DropdownOpening::OverCenter {
        from: PopupFrom::Bottom,
    });
    dd.hovered = Some(1);
    dd.render(frame);

    // Col 3: #13 GlassPopover (Morph + Description + Quiet/Solid GlassPopoverClose Actions)
    let c3 = RectF::new(720.0, 76.0, 322.0, 388.0);
    draw_section_card_bg(
        frame,
        c3,
        "#13 GlassPopover",
        "OverCenter/Edge morph & Quiet/Solid actions",
    );
    KitPainter::fill_circle(
        frame.underlay,
        c3.x + 76.0,
        c3.y + 280.0,
        56.0,
        Color::from_rgba8(34, 197, 94, 185),
    );
    let pop_closed = GlassPopover::new(
        "Open Popover",
        "Optics",
        vec![],
        RectF::new(c3.x + 28.0, c3.y + 62.0, 148.0, 38.0),
        (266.0, 196.0),
        false,
    );
    pop_closed.render(frame);

    let pop_open = GlassPopover::with_actions(
        "Inspect",
        Some(IconKind::Sliders),
        "Refraction Preset",
        "Tune bevel, frost blur, and RGB dispersion live on Vulkan 1.3.",
        vec![
            PopoverAction {
                label: "Cancel".into(),
                icon: None,
                solid: false,
            },
            PopoverAction {
                label: "Apply".into(),
                icon: Some(IconKind::Check),
                solid: true,
            },
        ],
        RectF::new(c3.x + 86.0, c3.y + 210.0, 148.0, 38.0),
        (266.0, 212.0),
        true,
    );
    pop_open.render(frame);

    // Col 4: #14 GlassMenu (4-side Grow trigger + Checkbox + Radio + open floating Submenu + Destructive)
    let c4 = RectF::new(1062.0, 76.0, 342.0, 388.0);
    draw_section_card_bg(
        frame,
        c4,
        "#14 GlassMenu",
        "4-side Grow + Checkbox/Radio + floating Submenu",
    );
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        RectF::new(c4.x + 16.0, c4.y + 224.0, c4.w - 32.0, 44.0),
        22.0,
        Point::from_xy(c4.x + 16.0, c4.y + 224.0),
        Point::from_xy(c4.x + c4.w - 16.0, c4.y + 224.0),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(236, 72, 153, 185)),
            GradientStop::new(1.0, Color::from_rgba8(59, 130, 246, 185)),
        ],
    );
    let mut menu = GlassMenu::with_trigger(
        RectF::new(c4.x + 14.0, c4.y + 58.0, 96.0, 34.0),
        IconKind::Ellipsis,
        "Menu",
        RectF::new(c4.x + 14.0, c4.y + 98.0, 178.0, 274.0),
        PopupSide::Bottom,
        vec![
            MenuEntry::Section("DISPLAY".into()),
            MenuEntry::Checkbox {
                label: "Dispersion".into(),
                checked: true,
            },
            MenuEntry::Checkbox {
                label: "Live Mip".into(),
                checked: true,
            },
            MenuEntry::Divider,
            MenuEntry::Section("THEME".into()),
            MenuEntry::Radio {
                label: "Light".into(),
                selected: true,
            },
            MenuEntry::Radio {
                label: "Dark".into(),
                selected: false,
            },
            MenuEntry::Submenu {
                icon: IconKind::Layers,
                label: "Presets".into(),
                items: vec!["Clear".into(), "Tinted".into(), "Crystal".into()],
                open: true,
            },
            MenuEntry::Divider,
            MenuEntry::Destructive {
                icon: IconKind::Trash,
                label: "Reset All".into(),
            },
        ],
        true,
    );
    menu.hovered_index = Some(1);
    menu.render(frame);

    // --- Bottom Row (y = 482..874, 3 columns) ---
    // Col 1: #15 GlassSearch (static label + expanded search result list)
    let b1 = RectF::new(36.0, 482.0, 442.0, 392.0);
    draw_section_card_bg(
        frame,
        b1,
        "#15 GlassSearch",
        "4 layer-icon SDF droplets retract on type; inline autocomplete + filter chips",
    );
    let layers = vec![
        SearchLayer::new("Mail", IconKind::Mail),
        SearchLayer::new("People", IconKind::Users),
        SearchLayer::new("Files", IconKind::Folder),
        SearchLayer::new("Actions", IconKind::Zap),
    ];
    frame.painter.draw_text_left(
        frame.overlay,
        "Idle: 4 layer-icon droplets bud off right edge",
        b1.x + 22.0,
        b1.y + 104.0,
        380.0,
        10.5,
        false,
        frame.palette.ink_muted,
    );

    let mut srch_active = GlassSearch::new(
        RectF::new(b1.x + 20.0, b1.y + 132.0, 400.0, 40.0),
        "Search…",
        "liq",
        vec![
            (IconKind::Sparkles, "LiquidGlassRenderer".into(), "Vulkan 1.3".into()),
            (IconKind::Layers, "BackdropMipPyramid".into(), "13-Tap".into()),
            (IconKind::Zap, "GlassSweep Pass 5".into(), "Shader".into()),
        ],
    )
    .with_layers(layers)
    .with_completion("liquid glass");
    srch_active.active_layer = Some(2);
    srch_active.render(frame);

    // Col 2: #16 GlassInput (static Adornments + Focused Clear Droplet; shaking Error input is dynamic)
    let b2 = RectF::new(498.0, 482.0, 444.0, 392.0);
    draw_section_card_bg(
        frame,
        b2,
        "#16 GlassInput",
        "Start/End adornments, pinched × clear droplet, 2px shake & floating Error pill",
    );

    let inp_adorn = GlassInput::new(
        RectF::new(b2.x + 24.0, b2.y + 78.0, 396.0, 40.0),
        "username",
        "design",
        false,
    )
    .with_label("Handle (Start Icon + End Suffix)")
    .with_start(InputAdornment::Icon(IconKind::Users))
    .with_end(InputAdornment::Text("@glass.dev".into()))
    .with_clearable(false);
    inp_adorn.render(frame);

    let mut inp_typed = GlassInput::new(
        RectF::new(b2.x + 24.0, b2.y + 158.0, 396.0, 40.0),
        "Email",
        "hello@liquidglass.dev",
        false,
    )
    .with_label("Email (Focused + Pinched × Clear Droplet)")
    .with_start(InputAdornment::Icon(IconKind::Mail));
    inp_typed.focused = true;
    inp_typed.clear_drop_spring.snap(1.0);
    inp_typed.render(frame);

    // Col 3: #18 GlassAccordion (Compact Pills + Prev/Next/Close & Bouncing Tiles)
    let b3 = RectF::new(962.0, 482.0, 442.0, 392.0);
    draw_section_card_bg(
        frame,
        b3,
        "#18 GlassAccordion — Compact Pills & Bouncing Tiles",
        "Compact Pills + nav discs; bouncing Tiles with 4-corner SDF",
    );

    frame.painter.draw_text_left(
        frame.overlay,
        "Compact Pills + Nav Discs",
        b3.x + 20.0,
        b3.y + 56.0,
        186.0,
        11.0,
        true,
        frame.palette.ink_secondary,
    );
    let acc_pills = GlassAccordion::new(
        AccordionVariant::Pills,
        (b3.x + 18.0, b3.y + 88.0),
        196.0,
        vec![
            ("Refraction", "Real Snell displacement bends underlay shapes.", true),
            ("Dispersion", "RGB edge offset along bevel normals.", false),
            ("Cohesion", "Smooth-min SDF bridges merge nearby glass.", false),
        ],
    )
    .with_pill_nav(true);
    acc_pills.render(frame);

    frame.painter.draw_text_left(
        frame.overlay,
        "Bouncing Tiles (4-Corner SDF)",
        b3.x + 226.0,
        b3.y + 56.0,
        198.0,
        11.0,
        true,
        frame.palette.ink_secondary,
    );
    let acc_tiles = GlassAccordion::new(
        AccordionVariant::Tiles,
        (b3.x + 226.0, b3.y + 88.0),
        198.0,
        vec![
            ("Wayland v3", "Atomic zero-lag glass protocol.", false),
            ("Vulkan 1.3", "Single instanced SDF shader.", true),
            ("13-Tap Mip", "Half-res dual Kawase pyramid.", false),
            ("60-120 Hz", "Analytical spring kinematics.", false),
        ],
    )
    .with_bounce(true);
    acc_tiles.render(frame);
}

/// Page 2 动态层：仅绘制受 `anim_t` 驱动的 `sel_open` / `srch_idle` / `inp_err` 并返回精确脏矩形
fn render_page_overlays_dynamic(frame: &mut GlassFrameBuilder, t: f32) -> Vec<RectF> {
    let mut dirty = Vec::with_capacity(3);
    let c1 = RectF::new(36.0, 76.0, 322.0, 388.0);
    let b1 = RectF::new(36.0, 482.0, 442.0, 392.0);
    let b2 = RectF::new(498.0, 482.0, 444.0, 392.0);

    let mut sel_open = GlassSelect::with_options(
        RectF::new(c1.x + 28.0, c1.y + 78.0, 266.0, 38.0),
        vec![
            SelectOption::new("Vulkan 1.3 Dynamic"),
            SelectOption::new("Wayland Direct DRM"),
            SelectOption::disabled("Legacy OpenGL (Off)"),
            SelectOption::new("13-Tap Compute Mip"),
        ],
        Some(0),
        true,
    )
    .with_label("Render Backend", "Choose backend");
    sel_open.open_spring.value = (0.80 + 0.08 * (t * 1.5).sin()).clamp(0.72, 0.90);
    sel_open.hovered_option = Some(1);
    sel_open.render(frame);
    dirty.push(RectF::new(c1.x + 20.0, c1.y + 50.0, 282.0, 238.0));

    let layers = vec![
        SearchLayer::new("Mail", IconKind::Mail),
        SearchLayer::new("People", IconKind::Users),
        SearchLayer::new("Files", IconKind::Folder),
        SearchLayer::new("Actions", IconKind::Zap),
    ];
    let mut srch_idle = GlassSearch::new(
        RectF::new(b1.x + 20.0, b1.y + 58.0, 400.0, 40.0),
        "Search components…",
        "",
        vec![],
    )
    .with_layers(layers);
    srch_idle.pulse_phase = t * 3.0;
    srch_idle.render(frame);
    dirty.push(RectF::new(b1.x + 14.0, b1.y + 53.0, 412.0, 47.0));

    let mut inp_err = GlassInput::new(
        RectF::new(b2.x + 24.0, b2.y + 240.0, 396.0, 40.0),
        "API Token",
        "bad_token_99",
        true,
    )
    .with_label("API Token (Invalid Shake + Floating Error Pill)")
    .with_error_message("Token must begin with lg_live_");
    inp_err.shake_progress = 0.20 + 0.35 * (t * 2.0).sin().abs();
    inp_err.clear_drop_spring.snap(0.62);
    inp_err.render(frame);
    dirty.push(RectF::new(b2.x + 14.0, b2.y + 212.0, 428.0, 114.0));

    dirty
}

/// Page 3 静态层：Components #7/#17/#19/#20 卡片底板、Toasters 与双 GlassDialog 复杂渐变舞台
fn render_page_surfaces_static(frame: &mut GlassFrameBuilder) {
    // --- Left Top: #7 GlassCard 背景卡片（跑马灯与 3 枚动态卡片在动态层绘制） ---
    let c_cards = RectF::new(36.0, 76.0, 668.0, 270.0);
    draw_section_card_bg(
        frame,
        c_cards,
        "#7 GlassCard — Weather · Activity Ring · Batteries over Scrolling Pill Marquee",
        "Two counter-scrolling edge-faded pill rows flow beneath convex glass rims for live refraction proof",
    );

    // --- Left Middle: #20 GlassDateReel 背景卡片（双滚轮在动态层绘制） ---
    let c_reel = RectF::new(36.0, 360.0, 668.0, 286.0);
    draw_section_card_bg(
        frame,
        c_reel,
        "#20 GlassDateReel — 5-Wheel DateTime & 3-Wheel Time (20°/row 3D Drum)",
        "Cylindrical foreshortening sits in Underlay so central crystal lens bends & magnifies the active row",
    );

    // --- Left Bottom: #19 GlassToaster & GlassToast (Collapsed Pile + Expanded Notification Center) ---
    let c_toast = RectF::new(36.0, 660.0, 668.0, 214.0);
    draw_section_card_bg(
        frame,
        c_toast,
        "#19 GlassToaster — Collapsed Pile & Expanded Notification Center (6 Types + Avatar)",
        "Left: stacked pile with 10px peek & depth scale; Right: expanded header (Show less / Clear) + Error & Loading",
    );
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        RectF::new(c_toast.x + 20.0, c_toast.y + 98.0, 628.0, 26.0),
        13.0,
        Point::from_xy(c_toast.x + 20.0, c_toast.y + 98.0),
        Point::from_xy(c_toast.x + 648.0, c_toast.y + 98.0),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(16, 185, 129, 175)),
            GradientStop::new(0.5, Color::from_rgba8(59, 130, 246, 175)),
            GradientStop::new(1.0, Color::from_rgba8(249, 115, 22, 175)),
        ],
    );

    // Collapsed pile (3 stacked toasts)
    let mut pile = GlassToaster::new(
        RectF::new(c_toast.x + 20.0, c_toast.y + 78.0, 298.0, 52.0),
        "Notifications",
        false,
    );
    pile.gather_enabled = false;
    pile.push(
        GlassToast::new(RectF::new(0.0, 0.0, 298.0, 52.0), "Low frame budget", "", true)
            .with_kind(ToastKind::Warning),
    );
    pile.push(
        GlassToast::new(RectF::new(0.0, 0.0, 298.0, 52.0), "Mip pyramid rebuilt", "", true)
            .with_kind(ToastKind::Info),
    );
    pile.push(
        GlassToast::new(RectF::new(0.0, 0.0, 298.0, 52.0), "Preset exported", "Undo", true)
            .with_kind(ToastKind::Success)
            .with_description("21 glass optics saved")
            .with_avatar("LG", frame.palette.accent_blue),
    );
    pile.render(frame);
    frame.painter.draw_text_left(
        frame.overlay,
        "Collapsed pile (3 stacked, 10px peek)",
        c_toast.x + 24.0,
        c_toast.y + 186.0,
        290.0,
        10.5,
        false,
        frame.palette.ink_muted,
    );

    // Expanded notification center (header + 2 toasts: Error + Loading)
    let mut expanded = GlassToaster::new(
        RectF::new(c_toast.x + 340.0, c_toast.y + 56.0, 308.0, 44.0),
        "Notifications",
        true,
    );
    expanded.gather_enabled = false;
    expanded.push(
        GlassToast::new(RectF::new(0.0, 0.0, 308.0, 44.0), "Compiling SPIR-V…", "", true)
            .with_kind(ToastKind::Loading),
    );
    expanded.push(
        GlassToast::new(RectF::new(0.0, 0.0, 308.0, 44.0), "Shader validation failed", "Retry", true)
            .with_kind(ToastKind::Error),
    );
    expanded.render(frame);

    // --- Right Column: #17 GlassDialog (Form + Icon + Checkbox & 3-Button Vertical Stack Alert) ---
    let c_dlg = RectF::new(726.0, 76.0, 678.0, 798.0);
    draw_section_card_bg(
        frame,
        c_dlg,
        "#17 GlassDialog — Center-Scale Spring · Icon · Form · Checkbox · 3-Button Stack",
        "Pure center scaling keeps refraction locked; Apple HIG 2-button row & 3-button vertical stack with concentric radius",
    );

    let stage1 = RectF::new(c_dlg.x + 22.0, c_dlg.y + 62.0, c_dlg.w - 44.0, 346.0);
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        stage1,
        22.0,
        Point::from_xy(stage1.x, stage1.y),
        Point::from_xy(stage1.x + stage1.w, stage1.y + stage1.h),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(56, 189, 248, 220)),
            GradientStop::new(0.5, Color::from_rgba8(129, 140, 248, 215)),
            GradientStop::new(1.0, Color::from_rgba8(244, 114, 182, 220)),
        ],
    );
    KitPainter::fill_circle(
        frame.underlay,
        stage1.x + 120.0,
        stage1.y + 110.0,
        74.0,
        Color::from_rgba8(255, 210, 90, 220),
    );
    KitPainter::fill_circle(
        frame.underlay,
        stage1.x + stage1.w - 108.0,
        stage1.y + stage1.h - 82.0,
        80.0,
        Color::from_rgba8(16, 185, 129, 210),
    );

    let dlg1 = GlassDialog::new(
        stage1,
        RectF::new(stage1.x + 92.0, stage1.y + 24.0, 450.0, 298.0),
        "Save Glass Preset",
        "Store current bevel, frost, and dispersion curves as a reusable kit preset.",
        "Cancel",
        "Save Preset",
        true,
    )
    .with_icon(IconKind::Sparkles)
    .with_form_input("Preset name", "Crystal Alabaster")
    .with_dont_ask_again(true);
    dlg1.render(frame);

    let stage2 = RectF::new(c_dlg.x + 22.0, c_dlg.y + 430.0, c_dlg.w - 44.0, 346.0);
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        stage2,
        22.0,
        Point::from_xy(stage2.x, stage2.y),
        Point::from_xy(stage2.x + stage2.w, stage2.y + stage2.h),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(30, 41, 59, 235)),
            GradientStop::new(0.55, Color::from_rgba8(91, 33, 182, 225)),
            GradientStop::new(1.0, Color::from_rgba8(239, 68, 68, 215)),
        ],
    );
    KitPainter::fill_circle(
        frame.underlay,
        stage2.x + 136.0,
        stage2.y + 240.0,
        74.0,
        Color::from_rgba8(251, 146, 60, 210),
    );

    let dlg2 = GlassDialog::new(
        stage2,
        RectF::new(stage2.x + 122.0, stage2.y + 26.0, 390.0, 294.0),
        "Unsaved Optics Changes",
        "Your modified refraction parameters have not been exported yet.",
        "Cancel",
        "Save & Close",
        true,
    )
    .with_icon(IconKind::Warning)
    .with_three_stacked_actions("Discard Changes");
    dlg2.render(frame);
}

/// Page 3 动态层：仅重绘滚动跑马灯 + 3 枚 GlassCard + 双 GlassDateReel（跳过全静态 Toasters & 双 Dialog）
fn render_page_surfaces_dynamic(frame: &mut GlassFrameBuilder, t: f32) -> Vec<RectF> {
    let mut dirty = Vec::with_capacity(2);
    let c_cards = RectF::new(36.0, 76.0, 668.0, 270.0);
    let c_reel = RectF::new(36.0, 360.0, 668.0, 286.0);

    GlassCard::paint_marquee_pills_underlay(
        frame,
        RectF::new(c_cards.x + 16.0, c_cards.y + 56.0, c_cards.w - 32.0, 198.0),
        t * 1.4,
    );

    let mut weather = GlassCard::new(
        CardPreset::Weather,
        RectF::new(c_cards.x + 18.0, c_cards.y + 62.0, 202.0, 186.0),
    );
    weather.scroll_phase = t * 1.5;
    weather.render(frame);

    let mut activity = GlassCard::new(
        CardPreset::ActivityRing,
        RectF::new(c_cards.x + 233.0, c_cards.y + 62.0, 202.0, 186.0),
    );
    activity.scroll_phase = t * 1.3;
    activity.render(frame);

    let mut batteries = GlassCard::new(
        CardPreset::Batteries,
        RectF::new(c_cards.x + 448.0, c_cards.y + 62.0, 202.0, 186.0),
    );
    batteries.scroll_phase = t * 1.1;
    batteries.render(frame);
    dirty.push(RectF::new(c_cards.x + 10.0, c_cards.y + 50.0, c_cards.w - 20.0, 212.0));

    let mut dt_reel = GlassDateReel::with_mode(
        RectF::new(c_reel.x + 20.0, c_reel.y + 60.0, 396.0, 204.0),
        DateReelMode::DateTime,
        5,
        24,
    );
    dt_reel.set_column_offset(1, 8.0 + 0.04 * (t * 1.8).sin());
    dt_reel.render(frame);

    let mut time_reel = GlassDateReel::with_mode(
        RectF::new(c_reel.x + 434.0, c_reel.y + 60.0, 214.0, 204.0),
        DateReelMode::Time,
        15,
        12,
    );
    time_reel.set_column_offset(0, 6.0 + 0.03 * (t * 1.5).cos());
    time_reel.render(frame);
    dirty.push(RectF::new(c_reel.x + 14.0, c_reel.y + 54.0, c_reel.w - 28.0, 216.0));

    dirty
}

/// Page 4 静态层：Hero 渐变舞台、5 枚光学折射圆、NowPlaying/Schedule 卡片、DateReel、Tabs、按钮与 Toast
fn render_page_sweep_static(frame: &mut GlassFrameBuilder, cfg: &GalleryConfig) {
    let hero = RectF::new(48.0, 96.0, 1344.0, 756.0);
    let hero_stops = if frame.palette.is_light() {
        vec![
            GradientStop::new(0.0, Color::from_rgba8(224, 242, 254, 235)),
            GradientStop::new(0.5, Color::from_rgba8(237, 233, 254, 235)),
            GradientStop::new(1.0, Color::from_rgba8(254, 243, 199, 235)),
        ]
    } else {
        vec![
            GradientStop::new(0.0, Color::from_rgba8(14, 22, 40, 240)),
            GradientStop::new(0.5, Color::from_rgba8(24, 20, 52, 240)),
            GradientStop::new(1.0, Color::from_rgba8(16, 32, 46, 240)),
        ]
    };
    KitPainter::fill_gradient_rounded_rect(
        frame.underlay,
        hero,
        28.0,
        Point::from_xy(hero.x, hero.y),
        Point::from_xy(hero.x + hero.w, hero.y + hero.h),
        hero_stops,
    );
    for (cx, cy, r, col) in [
        (260.0f32, 280.0f32, 92.0f32, Color::from_rgba8(14, 165, 233, 210)),
        (720.0, 420.0, 124.0, Color::from_rgba8(255, 107, 53, 205)),
        (1180.0, 310.0, 96.0, Color::from_rgba8(139, 92, 246, 205)),
        (460.0, 680.0, 88.0, Color::from_rgba8(16, 185, 129, 205)),
        (1060.0, 690.0, 92.0, Color::from_rgba8(236, 72, 153, 200)),
    ] {
        KitPainter::fill_circle(frame.underlay, cx, cy, r, col);
    }

    // Showcase remaining CardPresets (NowPlaying & Schedule) + DateReel on the live wave stage
    let np_card = GlassCard::new(CardPreset::NowPlaying, RectF::new(96.0, 150.0, 360.0, 186.0));
    np_card.render(frame);
    let s_card = GlassCard::new(CardPreset::Schedule, RectF::new(984.0, 150.0, 360.0, 186.0));
    s_card.render(frame);
    let reel = GlassDateReel::date_picker(RectF::new(516.0, 150.0, 408.0, 186.0));
    reel.render(frame);

    let tabs = GlassTabs::new(
        vec![
            "Top Sweep".into(),
            "Center Ring".into(),
            "Page Gather".into(),
            "Candy".into(),
        ],
        RectF::new(96.0, 684.0, 560.0, 48.0),
        if cfg.gather_mode {
            2
        } else {
            match cfg.sweep_origin {
                SweepOrigin::Top => 0,
                SweepOrigin::Center => 1,
                _ => 3,
            }
        },
    );
    tabs.render(frame);

    let trigger_btn = GlassButton::tinted(
        "Trigger Sweep / Gather (Space)",
        RectF::new(686.0, 684.0, 294.0, 48.0),
        ControlSize::Lg,
        frame.palette.accent_blue,
    )
    .with_icon(IconKind::Sparkles);
    trigger_btn.render(frame);

    let toast = GlassToast::new(
        RectF::new(1004.0, 684.0, 340.0, 48.0),
        if cfg.gather_mode {
            "Pass 5 Page Gather + Ripple"
        } else {
            "Pass 5 Wave Sweep Active"
        },
        "Replay",
        true,
    )
    .with_kind(ToastKind::Info);
    toast.render(frame);
}

/// Page 4 动态层：发射 Pass 5 GPU 色波/汇聚参数 + 仅更新底部 1 行进度文字
fn render_page_sweep_dynamic(frame: &mut GlassFrameBuilder, cfg: &GalleryConfig) -> Vec<RectF> {
    if cfg.gather_mode {
        let mut gather = GlassGather::new([1174.0, 708.0]);
        gather.set_manual([1174.0, 708.0], 0.85, cfg.sweep_progress, cfg.sweep_dusk);
        frame.set_sweep(gather.to_wave_params());
    } else {
        let origin_px = match cfg.sweep_origin {
            SweepOrigin::Top => [720.0, 0.0],
            SweepOrigin::Bottom => [720.0, 900.0],
            SweepOrigin::Left => [0.0, 450.0],
            SweepOrigin::Right => [1440.0, 450.0],
            SweepOrigin::Center => [720.0, 450.0],
        };
        let mut sweep = GlassSweep::new(cfg.sweep_origin, origin_px, cfg.sweep_palette);
        sweep.dusk = cfg.sweep_dusk;
        sweep.set_static_progress(cfg.sweep_progress);
        sweep.render(frame);
    }

    let status = if cfg.gather_mode {
        format!(
            "#21 GlassGather (Pass 5 Mode 5) — Gravitational Page Lean (0.85) + 40px Ring Blur + Outward Ripple ({:.0}%)",
            cfg.sweep_progress * 100.0
        )
    } else {
        format!(
            "#21 GlassSweep — 4-Color Refractive Distortion Wave  |  Origin: {:?}  |  Palette: {:?}  |  Progress: {:.0}%",
            cfg.sweep_origin,
            cfg.sweep_palette,
            cfg.sweep_progress * 100.0
        )
    };
    frame.painter.draw_text_left(
        frame.overlay,
        &status,
        96.0,
        782.0,
        1240.0,
        14.0,
        true,
        frame.palette.ink_primary,
    );
    vec![RectF::new(90.0, 774.0, 1252.0, 32.0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_glass_kit::{
        GlassPalette, InvalidationDomain, InvalidationTracker, RetainedLayerCache,
    };
    use tiny_skia::Pixmap;

    #[test]
    fn retained_cache_matches_full_render_bit_exact_on_all_four_pages() {
        let mut painter = KitPainter::new();
        let mut u_cached = Pixmap::new(1440, 900).unwrap();
        let mut o_cached = Pixmap::new(1440, 900).unwrap();
        let mut u_fresh = Pixmap::new(1440, 900).unwrap();
        let mut o_fresh = Pixmap::new(1440, 900).unwrap();
        let mut panels_cached = Vec::with_capacity(64);
        let mut panels_fresh = Vec::with_capacity(64);
        let mut retained = RetainedLayerCache::new(true);
        let mut tracker = InvalidationTracker::new(1440, 900, 1.0);

        for page in [
            GalleryPage::Controls,
            GalleryPage::Overlays,
            GalleryPage::Surfaces,
            GalleryPage::Sweep,
        ] {
            tracker.bump(InvalidationDomain::Content);
            let palette = if matches!(page, GalleryPage::Overlays | GalleryPage::Sweep) {
                tracker.bump(InvalidationDomain::Style);
                GlassPalette::dark()
            } else {
                tracker.bump(InvalidationDomain::Style);
                GlassPalette::light()
            };
            let mut cfg = GalleryConfig {
                page,
                ..Default::default()
            };

            // 连续渲染 3 帧不同动画相位 + 瞬态光标/Tooltip 移动，验证三层分离与脏矩形无残影
            for (step, t) in [0.45f32, 1.15f32, 2.30f32].into_iter().enumerate() {
                cfg.anim_t = t;
                cfg.sweep_progress = (0.20 + step as f32 * 0.25) % 1.0;
                if step > 0 {
                    tracker.bump(InvalidationDomain::Dynamic);
                    tracker.bump(InvalidationDomain::Transient);
                }
                let tr = TransientOverlayState {
                    cursor_visible: true,
                    cursor_pos: (280.0 + step as f32 * 240.0, 260.0 + step as f32 * 140.0),
                    tooltip: Some(format!("Layer3 Step {step}")),
                    drag_preview: None,
                    transition_alpha: if step == 1 { 0.85 } else { 0.0 },
                };

                let mut sweep_c = None;
                let res = retained.render_three_layers(
                    &mut painter,
                    tracker.static_stamp(),
                    tracker.dynamic_version(),
                    tracker.transient_version(),
                    &mut u_cached,
                    &mut o_cached,
                    &mut panels_cached,
                    &mut sweep_c,
                    |painter, u, o, p| {
                        let mut static_sweep = None;
                        let mut sf = GlassFrameBuilder {
                            palette,
                            painter,
                            underlay: u,
                            overlay: o,
                            panels: p,
                            sweep: &mut static_sweep,
                            pointer_pos: tr.cursor_pos,
                        };
                        render_gallery_page_static(&mut sf, &cfg);
                    },
                    |painter, u, o, p, sw| {
                        let mut df = GlassFrameBuilder {
                            palette,
                            painter,
                            underlay: u,
                            overlay: o,
                            panels: p,
                            sweep: sw,
                            pointer_pos: tr.cursor_pos,
                        };
                        render_gallery_page_dynamic(&mut df, &cfg)
                    },
                    |painter, u, o, p| {
                        let mut ts = None;
                        let mut tf = GlassFrameBuilder {
                            palette,
                            painter,
                            underlay: u,
                            overlay: o,
                            panels: p,
                            sweep: &mut ts,
                            pointer_pos: tr.cursor_pos,
                        };
                        render_gallery_page_transient(&mut tf, &tr)
                    },
                );
                assert_eq!(res.static_hit, step > 0, "page={page:?} step={step}");

                // 对照组：从零全屏重建同一帧三层
                u_fresh.data_mut().fill(0);
                o_fresh.data_mut().fill(0);
                panels_fresh.clear();
                let mut sweep_f = None;
                {
                    let mut f = GlassFrameBuilder {
                        palette,
                        painter: &mut painter,
                        underlay: &mut u_fresh,
                        overlay: &mut o_fresh,
                        panels: &mut panels_fresh,
                        sweep: &mut sweep_f,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_all_three(&mut f, &cfg, &tr);
                }

                assert_eq!(
                    u_cached.data(),
                    u_fresh.data(),
                    "Underlay mismatch on page={page:?} step={step}"
                );
                assert_eq!(
                    o_cached.data(),
                    o_fresh.data(),
                    "Overlay mismatch on page={page:?} step={step}"
                );
                assert_eq!(
                    panels_cached.len(),
                    panels_fresh.len(),
                    "Panel count mismatch on page={page:?} step={step}"
                );
            }
        }
    }

    #[test]
    fn sweep_continuous_animation_separates_layers_and_never_retains_stale_frames() {
        let mut painter = KitPainter::new();
        let palette = GlassPalette::dark();
        let mut cfg = GalleryConfig {
            page: GalleryPage::Sweep,
            sweep_origin: SweepOrigin::Center,
            sweep_palette: SweepPalettePreset::GlacierCyan,
            sweep_progress: 0.08,
            ..Default::default()
        };
        let mut retained = RetainedLayerCache::new(true);
        let mut tracker = InvalidationTracker::new(1440, 900, 1.0);

        let mut u_c = Pixmap::new(1440, 900).unwrap();
        let mut o_c = Pixmap::new(1440, 900).unwrap();
        let mut p_c = Vec::with_capacity(32);
        let mut sw_c = None;

        let mut u_f = Pixmap::new(1440, 900).unwrap();
        let mut o_f = Pixmap::new(1440, 900).unwrap();
        let mut p_f = Vec::with_capacity(32);

        let mut static_builds = 0u32;
        let mut dynamic_builds = 0u32;
        let mut transient_builds = 0u32;
        let mut prev_overlay_bytes: Option<Vec<u8>> = None;

        // 连续推进 8 个 Sweep 位置，验证静态层仅构建 1 次、动态层实时更新绝不保留旧帧
        for (i, progress) in [0.08f32, 0.20, 0.34, 0.48, 0.62, 0.76, 0.88, 0.96]
            .into_iter()
            .enumerate()
        {
            cfg.sweep_progress = progress;
            if i > 0 {
                tracker.bump(InvalidationDomain::Dynamic);
                tracker.bump(InvalidationDomain::Transient);
            }
            let tr = TransientOverlayState {
                cursor_visible: true,
                cursor_pos: (180.0 + i as f32 * 140.0, 220.0 + i as f32 * 65.0),
                tooltip: Some(format!("Sweep {:.0}%", progress * 100.0)),
                drag_preview: Some((
                    RectF::new(160.0 + i as f32 * 110.0, 480.0, 170.0, 34.0),
                    "Dragging Preset".into(),
                )),
                transition_alpha: 0.0,
            };

            let res = retained.render_three_layers(
                &mut painter,
                tracker.static_stamp(),
                tracker.dynamic_version(),
                tracker.transient_version(),
                &mut u_c,
                &mut o_c,
                &mut p_c,
                &mut sw_c,
                |painter, u, o, p| {
                    static_builds += 1;
                    let mut ss = None;
                    let mut sf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ss,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_static(&mut sf, &cfg);
                },
                |painter, u, o, p, sw| {
                    dynamic_builds += 1;
                    let mut df = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: sw,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_dynamic(&mut df, &cfg)
                },
                |painter, u, o, p| {
                    transient_builds += 1;
                    let mut ts = None;
                    let mut tf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ts,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_transient(&mut tf, &tr)
                },
            );

            assert_eq!(static_builds, 1, "Static layer must never rebuild during Sweep motion");
            assert_eq!(res.static_hit, i > 0);
            assert!(!res.dynamic_hit);

            // 验证 Pass 5 Sweep 参数实时推进，未滞留旧帧
            let cur_sw = sw_c.expect("Sweep page must emit Pass 5 wave params");
            assert!(cur_sw.active);
            assert!(
                (cur_sw.progress - progress).abs() < 1e-4,
                "Sweep progress stale: expected {progress}, got {}",
                cur_sw.progress
            );

            // 验证每帧与从零全屏重建 100% bit-exact
            u_f.data_mut().fill(0);
            o_f.data_mut().fill(0);
            p_f.clear();
            let mut sw_f = None;
            {
                let mut f = GlassFrameBuilder {
                    palette,
                    painter: &mut painter,
                    underlay: &mut u_f,
                    overlay: &mut o_f,
                    panels: &mut p_f,
                    sweep: &mut sw_f,
                    pointer_pos: tr.cursor_pos,
                };
                render_gallery_page_all_three(&mut f, &cfg, &tr);
            }
            assert_eq!(u_c.data(), u_f.data(), "Sweep step {i} underlay stale");
            assert_eq!(o_c.data(), o_f.data(), "Sweep step {i} overlay stale");

            // 验证连续帧确实发生变化（绝无旧帧冻结）
            if let Some(prev) = &prev_overlay_bytes {
                assert_ne!(o_c.data(), prev.as_slice(), "Sweep step {i} retained previous frame!");
            }
            prev_overlay_bytes = Some(o_c.data().to_vec());
        }

        // 附加步骤：仅移动 Transient 光标（Sweep 暂停）-> Static 与 Dynamic 必须同时命中！
        tracker.bump(InvalidationDomain::Transient);
        let tr_only = TransientOverlayState {
            cursor_visible: true,
            cursor_pos: (1180.0, 260.0),
            tooltip: Some("Transient Only".into()),
            drag_preview: None,
            transition_alpha: 0.7,
        };
        let res_tr = retained.render_three_layers(
            &mut painter,
            tracker.static_stamp(),
            tracker.dynamic_version(),
            tracker.transient_version(),
            &mut u_c,
            &mut o_c,
            &mut p_c,
            &mut sw_c,
            |_, _, _, _| {
                static_builds += 1;
            },
            |_, _, _, _, _| {
                dynamic_builds += 1;
                Vec::new()
            },
            |painter, u, o, p| {
                transient_builds += 1;
                let mut ts = None;
                let mut tf = GlassFrameBuilder {
                    palette,
                    painter,
                    underlay: u,
                    overlay: o,
                    panels: p,
                    sweep: &mut ts,
                    pointer_pos: tr_only.cursor_pos,
                };
                render_gallery_page_transient(&mut tf, &tr_only)
            },
        );
        assert!(res_tr.static_hit && res_tr.dynamic_hit && !res_tr.transient_hit);
        assert_eq!(static_builds, 1);
        assert_eq!(dynamic_builds, 8);
        assert_eq!(transient_builds, 9);
        assert!(res_tr.damage_area_pct < 8.0);

        u_f.data_mut().fill(0);
        o_f.data_mut().fill(0);
        p_f.clear();
        let mut sw_f = None;
        {
            let mut f = GlassFrameBuilder {
                palette,
                painter: &mut painter,
                underlay: &mut u_f,
                overlay: &mut o_f,
                panels: &mut p_f,
                sweep: &mut sw_f,
                pointer_pos: tr_only.cursor_pos,
            };
            render_gallery_page_all_three(&mut f, &cfg, &tr_only);
        }
        assert_eq!(u_c.data(), u_f.data(), "Transient-only underlay mismatch");
        assert_eq!(o_c.data(), o_f.data(), "Transient-only overlay mismatch");
        assert!((sw_c.unwrap().progress - 0.96).abs() < 1e-4);
    }
}
