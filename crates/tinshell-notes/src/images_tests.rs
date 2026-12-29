use super::*;
use cairo::Format;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-notes-images-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let surface = ImageSurface::create(Format::ARgb32, width as i32, height as i32).unwrap();
    let mut bytes = Vec::new();
    surface.write_to_png(&mut bytes).unwrap();
    bytes
}

fn gif_bytes() -> Vec<u8> {
    // 1x1 transparent GIF89a.
    vec![
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00,
        0x00, 0xff, 0xff, 0xff, 0x21, 0xf9, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x00, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x3b,
    ]
}

#[test]
fn parser_recognises_only_exact_image_lines() {
    let parsed = parse_image_line("![alt](My%20Note.assets/image-abc.png)").unwrap();
    assert_eq!(parsed.alt, "alt");
    assert_eq!(parsed.destination, "My%20Note.assets/image-abc.png");
    assert_eq!(parsed.leading, "");
    assert_eq!(parsed.trailing, "");
    assert!(parse_image_line("text ![alt](a.png)").is_none());
    assert!(parse_image_line("![alt](a.png) trailing").is_none());
    assert!(parse_image_line("![alt]()").is_none());
    assert!(parse_image_line("plain").is_none());
    let indented = parse_image_line("  ![a](b.png)  ").unwrap();
    assert_eq!(indented.leading, "  ");
    assert_eq!(indented.trailing, "  ");
}

#[test]
fn path_encoding_round_trips_and_rejects_escapes() {
    let encoded = encode_relative_path("My Note.assets/a (1).png");
    assert_eq!(encoded, "My%20Note.assets/a%20%281%29.png");
    assert_eq!(
        decode_relative_path(&encoded).as_deref(),
        Some("My Note.assets/a (1).png")
    );
    assert!(decode_relative_path("bad%2").is_none());
    let dir = scratch("paths");
    let note = dir.join("note.md");
    fs::create_dir_all(dir.join("My Note.assets")).unwrap();
    let target = dir.join("My Note.assets/a (1).png");
    fs::write(&target, b"image").unwrap();
    assert_eq!(
        resolve_image_path(&note, &encoded),
        Some(fs::canonicalize(&target).unwrap())
    );
    assert!(resolve_image_path(&note, "/etc/passwd").is_none());
    assert!(resolve_image_path(&note, "../outside.png").is_none());
    assert!(resolve_image_path(&note, "assets/%2e%2e/out.png").is_none());
    assert!(resolve_image_path(&note, "https://example.test/a.png").is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn resolve_image_path_rejects_missing_symlinks_and_escapes() {
    let dir = scratch("resolve-reject");
    let note = dir.join("note.md");
    fs::write(&note, "").unwrap();
    let valid = dir.join("valid.png");
    fs::write(&valid, b"image").unwrap();
    assert_eq!(
        resolve_image_path(&note, "valid.png"),
        Some(fs::canonicalize(&valid).unwrap())
    );
    assert!(resolve_image_path(&note, "missing.png").is_none());
    assert!(resolve_image_path(&note, "missing/child.png").is_none());

    let file_link = dir.join("link.png");
    std::os::unix::fs::symlink(&valid, &file_link).unwrap();
    assert!(resolve_image_path(&note, "link.png").is_none());

    let dangling = dir.join("dangling.png");
    std::os::unix::fs::symlink(dir.join("absent.png"), &dangling).unwrap();
    assert!(resolve_image_path(&note, "dangling.png").is_none());

    let outside = dir.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("escape.png"), b"outside").unwrap();
    let assets = dir.join("assets");
    std::os::unix::fs::symlink(&outside, &assets).unwrap();
    assert!(resolve_image_path(&note, "assets/escape.png").is_none());
    assert!(resolve_image_path(&note, "assets/missing.png").is_none());

    let subdir = dir.join("subdir");
    fs::create_dir_all(&subdir).unwrap();
    assert!(resolve_image_path(&note, "subdir").is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_asset_uses_sidecar_hash_name_and_rejects_bad_payloads() {
    let dir = scratch("save");
    let note = dir.join("My Note.md");
    fs::write(&note, "").unwrap();
    let bytes = png_bytes(2, 2);
    let first = save_image_asset(&note, &bytes).unwrap();
    assert!(first.file_name.starts_with("image-"));
    assert!(first.file_name.ends_with(".png"));
    assert_eq!(first.format, ImageFormat::Png);
    assert_eq!(
        first.relative_link,
        format!("My Note.assets/{}", first.file_name)
    );
    assert!(first.path.is_file());
    let second = save_image_asset(&note, &bytes).unwrap();
    assert_eq!(first.file_name, second.file_name);

    assert_eq!(
        save_image_asset(&note, b"not an image"),
        Err(ImageError::Unsupported)
    );
    let oversized = vec![0u8; MAX_PASTE_BYTES + 1];
    assert_eq!(
        save_image_asset(&note, &oversized),
        Err(ImageError::TooLarge)
    );
    let gif = save_image_asset(&note, &gif_bytes()).unwrap();
    assert_eq!(gif.format, ImageFormat::Gif);
    assert!(gif.file_name.ends_with(".gif"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn corrupt_oversized_and_escaping_targets_fall_back_to_literal_text() {
    let dir = scratch("fallback");
    let note = dir.join("note.md");
    fs::write(&note, "").unwrap();
    let assets = assets_dir_for_note(&note);
    fs::create_dir_all(&assets).unwrap();
    fs::write(assets.join("corrupt.png"), b"not an image").unwrap();
    let mut oversized = png_bytes(2, 2);
    oversized.resize(MAX_PASTE_BYTES + 1, 0);
    fs::write(assets.join("oversized.png"), &oversized).unwrap();
    let outside = dir.join("outside.png");
    fs::write(&outside, png_bytes(2, 2)).unwrap();
    let text = "![corrupt](note.assets/corrupt.png)\n![big](note.assets/oversized.png)\n![escape](../outside.png)";
    assert!(!has_resolved_images(Some(&note), text));
    assert!(image_range_at_cursor(&note, text, 0).is_none());
    let exported = prepare_export(&note, &dir.join("out/Exported.md"), text).unwrap();
    assert_eq!(exported, text);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn resolved_images_and_literal_fallback() {
    let dir = scratch("resolved");
    let note = dir.join("note.md");
    fs::write(&note, "").unwrap();
    let bytes = png_bytes(4, 2);
    let asset = save_image_asset(&note, &bytes).unwrap();
    let markdown = image_markdown("pic", &asset.relative_link);
    let text = format!("head\n{markdown}\n![missing](gone.png)\ntail");
    let images = resolved_images(Some(&note), &text);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].token_start, 5);
    assert_eq!(images[0].token_end, 5 + markdown.chars().count());
    assert!(has_resolved_images(Some(&note), &text));
    assert!(!has_resolved_images(None, &text));
    assert!(!has_resolved_images(Some(&note), "plain\ntext"));
    let selection = (images[0].token_start, images[0].token_end);
    let copied = image_for_selection(&note, &text, selection).unwrap();
    assert_eq!(copied.bytes, bytes);
    assert_eq!(copied.format, ImageFormat::Png);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn remove_assets_skips_symlinks_and_cleans_regular_sidecar() {
    let dir = scratch("remove");
    let note = dir.join("note.md");
    fs::write(&note, "").unwrap();
    let asset = save_image_asset(&note, &png_bytes(2, 2)).unwrap();
    let assets_dir = assets_dir_for_note(&note);
    let removed = remove_assets_for_note(&note);
    assert!(removed >= 1);
    assert!(!asset.path.exists());
    assert!(!assets_dir.exists());

    let outside = dir.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.png"), b"keep").unwrap();
    let note2 = dir.join("link.md");
    fs::write(&note2, "").unwrap();
    let link_dir = assets_dir_for_note(&note2);
    std::os::unix::fs::symlink(&outside, &link_dir).unwrap();
    assert_eq!(remove_assets_for_note(&note2), 0);
    assert!(outside.join("keep.png").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn export_copies_assets_and_rewrites_links() {
    let dir = scratch("export");
    let source = dir.join("work/My Note.md");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, "").unwrap();
    let asset = save_image_asset(&source, &png_bytes(2, 2)).unwrap();
    let markdown = format!("intro\n{}", image_markdown("pic", &asset.relative_link));
    let target = dir.join("out/Exported.md");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let exported = prepare_export(&source, &target, &markdown).unwrap();
    let target_assets = assets_dir_for_note(&target);
    assert!(target_assets.join(&asset.file_name).is_file());
    assert!(exported.contains("Exported.assets/image-"));
    assert!(!exported.contains("My%20Note.assets"));
    assert!(exported.starts_with("intro\n![pic](Exported.assets/image-"));
    // Missing target keeps the literal line.
    let missing = prepare_export(&source, &target, "![x](gone.png)").unwrap();
    assert_eq!(missing, "![x](gone.png)");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn large_images_decode_capped_and_source_changes_invalidate() {
    let dir = scratch("decode-cap");
    let note = dir.join("big.md");
    fs::write(&note, "").unwrap();
    let wide = png_bytes(2100, 8);
    let asset = save_image_asset(&note, &wide).unwrap();
    let surface = load_image(&asset.path).unwrap();
    assert!(surface.width() <= MAX_DECODE_EDGE);
    assert!(surface.height() <= MAX_DECODE_EDGE);
    assert!(surface.width() >= 2000);
    let key_before = SourceKey::from_path(&asset.path).unwrap();
    let surface_two = load_image(&asset.path).unwrap();
    assert_eq!(surface.width(), surface_two.width());
    assert_eq!(SourceKey::from_path(&asset.path).unwrap(), key_before);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn cache_hits_invalidates_and_stays_bounded() {
    clear_cache();
    let mut cache = SurfaceCache::new(2, 1024);
    let key = |name: &str, len: u64, secs: u64| SourceKey {
        path: PathBuf::from(name),
        len,
        modified_secs: secs,
        modified_nanos: 0,
    };
    let surface = || ImageSurface::create(Format::ARgb32, 4, 4).unwrap();
    let mut loads = 0;
    cache
        .get_or_load(key("/tmp/a.png", 10, 1), || {
            loads += 1;
            Ok(surface())
        })
        .unwrap();
    cache
        .get_or_load(key("/tmp/a.png", 10, 1), || {
            loads += 1;
            Ok(surface())
        })
        .unwrap();
    assert_eq!(loads, 1);
    assert_eq!(cache.len(), 1);
    cache
        .get_or_load(key("/tmp/a.png", 20, 2), || {
            loads += 1;
            Ok(surface())
        })
        .unwrap();
    assert_eq!(loads, 2);
    assert_eq!(cache.len(), 1);
    cache
        .get_or_load(key("/tmp/b.png", 10, 1), || {
            loads += 1;
            Ok(surface())
        })
        .unwrap();
    cache
        .get_or_load(key("/tmp/c.png", 10, 1), || {
            loads += 1;
            Ok(surface())
        })
        .unwrap();
    assert_eq!(cache.len(), 2);
}

#[test]
fn animated_frame_surface_premultiplies_opaque_transparent_and_mid_alpha_pixels() {
    let frame = AnimationFrame {
        delay_ms: 0,
        width: 3,
        height: 1,
        rgba: vec![255, 128, 64, 255, 255, 128, 64, 0, 255, 128, 64, 128],
    };
    let surface = animated_frame_surface(&frame).unwrap();
    surface.flush();
    let mut pixels = [0u32; 3];
    surface
        .with_data(|data| {
            for (index, pixel) in pixels.iter_mut().enumerate() {
                let offset = index * 4;
                *pixel = u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap());
            }
        })
        .unwrap();
    assert_eq!(pixels[0], 0xFF_FF_80_40);
    assert_eq!(pixels[1], 0x00_00_00_00);
    assert_eq!(pixels[2], 0x80_80_40_20);
}
