//! Vector marks drawn on a 24-unit grid, independent of system icon fonts.
use crate::{state::NavTab, theme::*};
use eframe::egui::*;

pub fn navigation(p: &Painter, c: Pos2, tab: NavTab, color: Color32) {
    let xy = |x: f32, y: f32| c + vec2(x, y) * 0.8;
    let s = Stroke::new(1.55_f32, color);
    let line = |points: &[(i8, i8)]| {
        p.add(Shape::line(
            points
                .iter()
                .map(|&(x, y)| xy(x as f32, y as f32))
                .collect(),
            s,
        ));
    };
    let circle = |x, y, r| {
        p.circle_stroke(xy(x, y), r, s);
    };
    match tab {
        NavTab::Apps => {
            for x in [-5., 5.] {
                for y in [-5., 5.] {
                    p.rect_stroke(Rect::from_center_size(xy(x, y), Vec2::splat(5.5)), 1.2, s);
                }
            }
        }
        NavTab::Runtime => {
            line(&[(-11, 0), (-6, 0), (-3, -9), (2, 9), (6, 0), (11, 0)]);
        }
        NavTab::Root => {
            line(&[
                (0, -10),
                (8, -7),
                (8, 1),
                (6, 6),
                (0, 10),
                (-6, 6),
                (-8, 1),
                (-8, -7),
                (0, -10),
            ]);
            line(&[(-3, 0), (-1, 2), (4, -3)]);
        }
        NavTab::Modules => {
            line(&[(-10, -5), (0, -10), (10, -5), (0, 0), (-10, -5)]);
            for y in [0, 5] {
                line(&[(-10, y), (0, y + 5), (10, y)]);
            }
        }
        NavTab::Installer => {
            line(&[(0, -10), (0, 3)]);
            line(&[(-5, -2), (0, 3), (5, -2)]);
            line(&[(-9, 3), (-9, 9), (9, 9), (9, 3)]);
        }
        NavTab::Permissions => {
            circle(-4., 4., 4.);
            line(&[(0, 0), (9, -9)]);
            line(&[(6, -6), (9, -3)]);
        }
        NavTab::Profiles => {
            circle(0., -4., 3.8);
            line(&[(-8, 9), (-7, 5), (-4, 3), (4, 3), (7, 5), (8, 9)]);
        }
        NavTab::Diagnostics => {
            p.rect_stroke(Rect::from_center_size(c, vec2(16., 13.)), 2., s);
            line(&[(-6, -3), (-3, 0), (-6, 3)]);
            line(&[(0, 3), (5, 3)]);
        }
        NavTab::Recovery => {
            p.add(Shape::line(
                (0..=32)
                    .map(|i| c + Vec2::angled(3.8 + i as f32 * 0.17) * 7.5)
                    .collect(),
                s,
            ));
            line(&[(-9, -10), (-9, -4), (-3, -4)]);
            line(&[(0, -4), (0, 0), (4, 2)]);
        }
    }
}
pub fn mark(p: &Painter, c: Pos2) {
    for i in (0i32..3).rev() {
        let a = c + vec2(0., (i - 1) as f32 * 6.);
        let face = vec![
            a + vec2(-15., 0.),
            a + vec2(0., -8.),
            a + vec2(15., 0.),
            a + vec2(0., 8.),
        ];
        p.add(Shape::convex_polygon(
            face,
            [SECONDARY, ACCENT, PRIMARY][i as usize],
            Stroke::new(1.5_f32, BG_BASE),
        ));
    }
}
pub fn package(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), XL * 4.), Sense::hover());
    let p = ui.painter_at(rect);
    let c = rect.center();
    for i in -12..=12 {
        for j in -3..=3 {
            if i * i + 4 * j * j < 144 {
                p.circle_filled(c + vec2(i as f32, j as f32) * MD, LINE, BORDER_SUBTLE);
            }
        }
    }
    let point = |x, y| c + vec2(x, y);
    let edge = Stroke::new(1.35_f32, TEXT_MUTED);
    let face = |pts: &[(f32, f32)], fill| {
        p.add(Shape::convex_polygon(
            pts.iter().map(|&(x, y)| point(x, y)).collect(),
            fill,
            edge,
        ));
    };
    face(
        &[(-28., -10.), (0., 4.), (0., 34.), (-28., 20.)],
        BG_ELEVATED,
    );
    face(&[(0., 4.), (28., -10.), (28., 20.), (0., 34.)], BG_BASE);
    face(
        &[(-28., -10.), (0., -24.), (28., -10.), (0., 4.)],
        BORDER_SUBTLE,
    );
    face(
        &[(-28., -10.), (-40., -22.), (-12., -36.), (0., -24.)],
        BG_ELEVATED,
    );
    face(
        &[(28., -10.), (40., -22.), (12., -36.), (0., -24.)],
        BG_ELEVATED,
    );
    p.add(Shape::convex_polygon(
        vec![
            point(-20., -10.),
            point(0., -20.),
            point(20., -10.),
            point(0., 0.),
        ],
        PRIMARY,
        Stroke::new(LINE, ACCENT),
    ));
    face(
        &[(-28., -10.), (0., 4.), (-12., 16.), (-40., 2.)],
        BG_ELEVATED,
    );
    face(&[(28., -10.), (0., 4.), (12., 16.), (40., 2.)], BG_ELEVATED);
}
