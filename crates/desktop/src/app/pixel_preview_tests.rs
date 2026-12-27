//! 68i: the window's page previews through the RPC worker's raw-pixel path (pixels.rs) against a real host: `render.pixels`,
//! the held pixels, their decode, and the fallback to `render.get` and its PNG on a host without `render.pixels`.

use std::collections::BTreeSet;

use designllm_contracts::{Intent, Operation, Page, Size};
use eframe::egui::Pos2;

use super::test_support::{Host, Window};

/// A canvas of `pages` slides, each with one rectangle.
fn slides(host: &mut Host, pages: usize) -> String {
    let id = host.create("canvas", "픽셀 미리보기");
    let operations = (1..pages).map(|index| Operation::InsertPage { index: index as u32, page: Page::new(format!("extra-{index}"), Size::slide()) }).collect();
    let intents: BTreeSet<Intent> = [Intent::Content].into_iter().collect();
    if pages > 1 {
        host.apply(&id, operations, intents).expect("the pages are made");
    }
    id
}

fn methods(window: &Window) -> Vec<&str> {
    window.calls.iter().map(|(method, ..)| method.as_str()).collect()
}

#[test]
fn a_page_is_drawn_from_raw_pixels_and_no_stand_in_reaches_the_host() {
    let mut host = Host::start();
    let id = slides(&mut host, 1);
    let mut window = Window::open_with_pixel_previews(&mut host, &id, false);
    window.draw(&mut host, 1.0);
    let page = window.app.page_textures.get(&0).expect("page 0 has a texture");
    assert!(!page.snapshot_id.is_empty());
    let sent = methods(&window);
    assert!(sent.contains(&"render.pixels"), "{sent:?}");
    assert!(!sent.contains(&"render.get") && !sent.contains(&"asset.read"), "no PNG path: {sent:?}");
    // The snapshot of render.pixels answers the board's hit test.
    let rect = window.app.board_rect.expect("the board is drawn");
    window.click(&mut host, 1.0, Pos2::new(rect.center().x, rect.center().y), false);
    assert!(methods(&window).contains(&"render.hit_test"));
    assert!(window.message().is_none(), "{:?}", window.message());
}

#[test]
fn a_host_without_render_pixels_draws_the_page_from_render_get_and_its_png() {
    let mut host = Host::start();
    let id = slides(&mut host, 1);
    let mut window = Window::open_with_pixel_previews(&mut host, &id, true);
    window.draw(&mut host, 1.0);
    assert!(window.app.page_textures.contains_key(&0), "page 0 has a texture");
    let sent = methods(&window);
    assert!(sent.contains(&"render.pixels") && sent.contains(&"render.get") && sent.contains(&"asset.read"), "{sent:?}");
    assert!(window.message().is_none(), "{:?}", window.message());
}

#[test]
fn every_visible_page_of_a_zoomed_out_board_gets_its_raw_pixels() {
    let mut host = Host::start();
    let id = slides(&mut host, 8);
    let mut window = Window::open_with_pixel_previews(&mut host, &id, false);
    let view = window.app.view();
    view.zoom = 0.05;
    view.fitted = true;
    window.draw(&mut host, 1.0);
    window.draw(&mut host, 1.0);
    let drawn: Vec<u32> = (0..8).filter(|page| window.app.page_textures.contains_key(page)).collect();
    assert!(drawn.len() >= 4, "at least four pages are drawn: {drawn:?}");
    let sent = methods(&window);
    assert!(!sent.contains(&"asset.read") && !sent.contains(&"render.get"), "{sent:?}");
    assert!(window.message().is_none(), "{:?}", window.message());
}

#[test]
fn texture_audit_revisit_reloads_evicted_pixels_and_keeps_layout() {
    use eframe::egui::{Color32, ColorImage, Vec2};
    let mut host = Host::start();
    let id = slides(&mut host, 6);
    let mut window = Window::open_with_pixel_previews(&mut host, &id, false);
    window.app.view().zoom = 1.0;
    window.app.view().fitted = true;
    window.app.view().pan = Vec2::ZERO;
    window.settled_draw(&mut host, 1.0);
    let mut snapshot = window.app.render.clone().unwrap();
    snapshot.profile.dpi = 96;
    let transform = window.app.page_transforms[&0].clone();
    // Supply real egui textures without rasterizing the same large page repeatedly.
    for index in 2..6 {
        snapshot.scene.pages[0].page_index = index;
        window.app.requested_pages.insert(index, (96, snapshot.revision));
        window.app.page_transforms.insert(index, transform.clone());
        let image = ColorImage::filled([2048, 2048], Color32::WHITE);
        window.app.store_page_image(&window.ctx, index, &snapshot, image);
    }
    window.frame(&mut host, 1.0, Vec::new());
    let pages = || window.ctx.tex_manager().read().allocated()
        .filter(|(_, meta)| meta.name.starts_with("page-"))
        .map(|(_, meta)| (meta.name.clone(), meta.bytes_used())).collect::<Vec<_>>();
    let held = pages();
    assert!(held.iter().any(|(name, _)| name == "page-0"));
    let offscreen: usize = held.iter().filter(|(name, _)| name != "page-0").map(|(_, bytes)| bytes).sum();
    assert_eq!(offscreen, 3 * 2048 * 2048 * 4, "retain the three pages that fit");
    let index = (2..6).find(|i| !held.iter().any(|(name, _)| *name == format!("page-{i}"))).unwrap();
    assert_eq!(window.app.page_textures[&index].page.page_index, index);
    assert!(!window.app.page_transforms.contains_key(&index), "a blank page must not use the old hit-test transform");
    let slots = crate::board::arrange(designllm_contracts::ArtifactKind::Canvas, &window.app.page_sizes(), 1.0);
    window.app.view().pan = -slots[index as usize].world.min.to_vec2();
    let mark = window.calls.len();
    window.draw(&mut host, 1.0);
    assert!(window.app.page_transforms.contains_key(&index));
    assert_eq!(window.calls[mark..].iter().filter(|(m, p, _)| m == "render.pixels" && p["page_index"] == index).count(), 1);
    assert!(window.ctx.tex_manager().read().allocated().any(|(_, meta)| meta.name == format!("page-{index}")));
}

#[test]
fn texture_audit_zoom_out_then_back_requests_the_same_region() {
    use eframe::egui::{Color32, ColorImage, Modifiers, Vec2};
    let mut host = Host::start();
    let id = slides(&mut host, 1);
    let mut window = Window::open_with_pixel_previews(&mut host, &id, false);
    window.settled_draw(&mut host, 1.0);
    let zoom = |window: &mut Window, value| {
        let view = window.app.view();
        view.zoom = value;
        view.pan = Vec2::ZERO;
        view.zoom_changed = Some(f64::NEG_INFINITY);
        window.frame_unanswered(1.0, Vec::new(), Modifiers::NONE);
        window.work.try_iter().filter(|work| matches!(work, crate::rpc::Work::Call { method, params, .. }
            if method == "render.get" && params["region"].is_object())).count()
    };
    assert_eq!(zoom(&mut window, 8.0), 1);
    let (region, dpi, _) = window.app.requested_regions[&0];
    let mut snapshot = window.app.render.clone().unwrap();
    snapshot.profile.dpi = dpi;
    snapshot.preview_transform.as_mut().unwrap().crop = Some(region);
    let read_count = |window: &mut Window| {
        let action = super::PendingAction::RenderRegion { page_index: 0 };
        let payload = crate::rpc::RpcPayload::Json(serde_json::to_value(&snapshot).unwrap());
        window.app.handle_payload(&window.ctx, 0, action, payload);
        window.work.try_iter().filter(|work| matches!(work, crate::rpc::Work::ReadAsset { .. })).count()
    };
    assert_eq!(read_count(&mut window), 1);
    window.app.store_region_image(&window.ctx, 0, &snapshot, region, ColorImage::filled([2, 2], Color32::WHITE));
    assert_eq!(zoom(&mut window, 1.0), 0);
    assert!(window.app.region_textures.is_empty());
    assert_eq!(read_count(&mut window), 0, "a late render reply must not fetch any pixels");
    window.app.store_region_image(&window.ctx, 0, &snapshot, region, ColorImage::filled([2, 2], Color32::WHITE));
    assert!(window.app.region_textures.is_empty(), "a late reply must not recreate a discarded region");
    assert_eq!(zoom(&mut window, 8.0), 1);
    assert_eq!(zoom(&mut window, 8.0), 0);
}
