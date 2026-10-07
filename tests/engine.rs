use dust::engine::{Command, Document, Editor, Region, Transform};

fn doc8() -> Document {
    Document::new("t".into(), 8, 8).unwrap()
}

fn ed(doc: Document) -> Editor {
    Editor::new(doc).unwrap()
}

fn paint(ed: &mut Editor, cmds: Vec<Command>) {
    let rev = ed.revision;
    ed.apply(&cmds, Some(rev)).unwrap();
}

fn px(ed: &Editor, frame: usize, x: u32, y: u32) -> [u8; 4] {
    let p = ed.doc.composite(frame).unwrap();
    p[(y * ed.doc.width + x) as usize]
}

#[test]
fn stroke_paints_connected_line() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[0, 0], [3, 0]],
            color: [255, 0, 0, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        }],
    );
    assert_eq!(px(&e, 0, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&e, 0, 2, 0), [255, 0, 0, 255]);
    assert_eq!(px(&e, 0, 7, 7), [0, 0, 0, 0]);
}

#[test]
fn failed_batch_leaves_state_untouched() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[1, 1]],
            color: [1, 2, 3, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        }],
    );
    let before = e.doc.clone();
    let rev = e.revision;
    let bad = vec![
        Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[2, 2]],
            color: [9, 9, 9, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        },
        Command::Stroke {
            frame: 0,
            layer: 99,
            points: vec![[2, 2]],
            color: [9, 9, 9, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        },
    ];
    assert!(e.apply(&bad, Some(rev)).is_err());
    assert_eq!(e.doc, before);
    assert_eq!(e.revision, rev);
}

#[test]
fn stale_revision_is_rejected_without_mutation() {
    let mut e = ed(doc8());
    let before = e.doc.clone();
    let err = e.apply(
        &[Command::Clear {
            frame: 0,
            layer: 0,
            rect: None,
        }][..],
        Some(e.revision + 5),
    );
    assert!(err.is_err());
    assert_eq!(e.doc, before);
    assert_eq!(e.revision, 0);
}

#[test]
fn locked_layers_reject_edits() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::SetLayer {
            layer: 0,
            name: None,
            visible: None,
            locked: Some(true),
            opacity: None,
        }],
    );
    let rev = e.revision;
    assert!(
        e.apply(
            &[Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[0, 0]],
                color: [1, 1, 1, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            }],
            Some(rev)
        )
        .is_err()
    );
    assert!(
        e.apply(
            &[Command::ReplaceColor {
                from: [0, 0, 0, 0],
                to: [1, 1, 1, 255]
            }],
            Some(rev)
        )
        .is_err()
    );
    assert_eq!(e.revision, rev);
}

#[test]
fn cannot_delete_last_layer_or_frame() {
    let mut e = ed(doc8());
    assert!(
        e.apply(&[Command::DeleteLayer { layer: 0 }], Some(0))
            .is_err()
    );
    assert!(
        e.apply(&[Command::DeleteFrame { frame: 0 }], Some(0))
            .is_err()
    );
    assert_eq!(e.revision, 0);
}

#[test]
fn move_frame_keeps_positional_tags() {
    let mut e = ed(doc8());
    // Three frames with distinct marker pixels.
    for i in 1..3 {
        paint(
            &mut e,
            vec![Command::AddFrame {
                copy: None,
                duration_ms: 100,
            }],
        );
        let _ = i;
    }
    for (f, v) in [(0usize, 10u8), (1, 20), (2, 30)] {
        paint(
            &mut e,
            vec![Command::Stroke {
                frame: f,
                layer: 0,
                points: vec![[0, 0]],
                color: [v, 0, 0, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            }],
        );
    }
    paint(
        &mut e,
        vec![Command::SetTags {
            tags: vec![dust::engine::Tag {
                name: "a".into(),
                from: 0,
                to: 0,
            }],
        }],
    );
    paint(&mut e, vec![Command::MoveFrame { frame: 0, to: 2 }]);
    // Content moved: old frame 0 (value 10) is now at index 2.
    assert_eq!(px(&e, 2, 0, 0), [10, 0, 0, 255]);
    assert_eq!(px(&e, 0, 0, 0), [20, 0, 0, 255]);
    // Tags are positional ranges, so the range itself is unchanged.
    assert_eq!(e.doc.tags.len(), 1);
    assert_eq!((e.doc.tags[0].from, e.doc.tags[0].to), (0, 0));
}

#[test]
fn delete_frame_shifts_and_clips_tags() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::AddFrame {
            copy: None,
            duration_ms: 100,
        }],
    );
    paint(
        &mut e,
        vec![Command::AddFrame {
            copy: None,
            duration_ms: 100,
        }],
    );
    paint(
        &mut e,
        vec![Command::SetTags {
            tags: vec![
                dust::engine::Tag {
                    name: "solo".into(),
                    from: 1,
                    to: 1,
                },
                dust::engine::Tag {
                    name: "span".into(),
                    from: 0,
                    to: 2,
                },
            ],
        }],
    );
    paint(&mut e, vec![Command::DeleteFrame { frame: 1 }]);
    let tags: std::collections::HashMap<_, _> = e
        .doc
        .tags
        .iter()
        .map(|t| (t.name.clone(), (t.from, t.to)))
        .collect();
    assert!(!tags.contains_key("solo"));
    assert_eq!(tags["span"], (0, 1));
}

#[test]
fn paste_is_exact_across_frames_and_layers() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::AddLayer { name: "L2".into() },
            Command::AddFrame {
                copy: None,
                duration_ms: 100,
            },
        ],
    );
    // Source: opaque red + transparent checker on frame 0, layer 0.
    paint(
        &mut e,
        vec![Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[0, 0]],
            color: [255, 0, 0, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        }],
    );
    let src: Vec<[u8; 4]> = e.doc.frames[0].cels[0].as_ref().clone();
    // Paste the 8x8 source onto frame 1, layer 1 at an offset; clipping keeps it in bounds.
    paint(
        &mut e,
        vec![Command::Paste {
            frame: 1,
            layer: 1,
            x: 2,
            y: 2,
            width: 8,
            height: 8,
            pixels: src,
        }],
    );
    let dst = &e.doc.frames[1].cels[1];
    assert_eq!(dst[(2 * 8 + 2) as usize], [255, 0, 0, 255]);
    // Transparent source pixels overwrite exactly (no blending, no skipping).
    assert_eq!(dst[(7 * 8 + 7) as usize], [0, 0, 0, 0]);
    // Source cel is untouched by the paste.
    assert_eq!(e.doc.frames[0].cels[0][0], [255, 0, 0, 255]);
}

#[test]
fn paste_validates_shape_and_lock() {
    let mut e = ed(doc8());
    assert!(
        e.apply(
            &[Command::Paste {
                frame: 0,
                layer: 0,
                x: 0,
                y: 0,
                width: 2,
                height: 2,
                pixels: vec![[1, 1, 1, 255]],
            }],
            Some(0)
        )
        .is_err()
    );
    paint(
        &mut e,
        vec![Command::SetLayer {
            layer: 0,
            name: None,
            visible: None,
            locked: Some(true),
            opacity: None,
        }],
    );
    let rev = e.revision;
    assert!(
        e.apply(
            &[Command::Paste {
                frame: 0,
                layer: 0,
                x: 0,
                y: 0,
                width: 1,
                height: 1,
                pixels: vec![[1, 1, 1, 255]],
            }],
            Some(rev)
        )
        .is_err()
    );
}

#[test]
fn replace_color_updates_pixels_and_palette() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::SetPalette {
                colors: vec![[10, 20, 30, 255]],
            },
            Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[0, 0]],
                color: [10, 20, 30, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            },
            Command::ReplaceColor {
                from: [10, 20, 30, 255],
                to: [40, 50, 60, 255],
            },
        ],
    );
    assert_eq!(px(&e, 0, 0, 0), [40, 50, 60, 255]);
    assert!(e.doc.palette.contains(&[40, 50, 60, 255]));
}

#[test]
fn clear_only_touches_region() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::Rect {
                frame: 0,
                layer: 0,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                color: [5, 5, 5, 255],
                filled: true,
            },
            Command::Clear {
                frame: 0,
                layer: 0,
                rect: Some(Region {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                }),
            },
        ],
    );
    assert_eq!(px(&e, 0, 0, 0), [0, 0, 0, 0]);
    assert_eq!(px(&e, 0, 4, 4), [5, 5, 5, 255]);
}

#[test]
fn stamp_rejects_unmapped_chars_but_allows_spaces() {
    let mut e = ed(doc8());
    let mut colors = std::collections::BTreeMap::new();
    colors.insert('#', [1, 1, 1, 255]);
    let rev = e.revision;
    assert!(
        e.apply(
            &[Command::Stamp {
                frame: 0,
                layer: 0,
                x: 0,
                y: 0,
                rows: vec!["#?".into()],
                colors: colors.clone(),
            }],
            Some(rev)
        )
        .is_err()
    );
    assert_eq!(e.revision, rev);
    paint(
        &mut e,
        vec![Command::Stamp {
            frame: 0,
            layer: 0,
            x: 0,
            y: 0,
            rows: vec!["# ".into()],
            colors,
        }],
    );
    assert_eq!(px(&e, 0, 0, 0), [1, 1, 1, 255]);
    assert_eq!(px(&e, 0, 1, 0), [0, 0, 0, 0]);
}

#[test]
fn transform_rules() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[0, 0]],
            color: [7, 7, 7, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        }],
    );
    // Quarter turns require a square region.
    let rev = e.revision;
    assert!(
        e.apply(
            &[Command::Transform {
                frame: 0,
                layer: 0,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 3,
                    height: 2
                },
                kind: Transform::Rotate90,
            }],
            Some(rev)
        )
        .is_err()
    );
    paint(
        &mut e,
        vec![Command::Transform {
            frame: 0,
            layer: 0,
            rect: Region {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            kind: Transform::FlipX,
        }],
    );
    assert_eq!(px(&e, 0, 1, 0), [7, 7, 7, 255]);
    assert_eq!(px(&e, 0, 0, 0), [0, 0, 0, 0]);
}

#[test]
fn blit_cut_moves_pixels() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[0, 0]],
                color: [3, 3, 3, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            },
            Command::Blit {
                frame: 0,
                layer: 0,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                x: 5,
                y: 5,
                cut: true,
            },
        ],
    );
    assert_eq!(px(&e, 0, 0, 0), [0, 0, 0, 0]);
    assert_eq!(px(&e, 0, 5, 5), [3, 3, 3, 255]);
}

#[test]
fn undo_redo_are_revisioned() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::Clear {
            frame: 0,
            layer: 0,
            rect: None,
        }],
    );
    assert_eq!(e.revision, 1);
    e.undo().unwrap();
    assert_eq!(e.revision, 2);
    e.redo().unwrap();
    assert_eq!(e.revision, 3);
    assert!(e.redo().is_err());
}

#[test]
fn resize_scale_uses_nearest_neighbor_blocks() {
    let mut e = ed(Document::new("s".into(), 2, 2).unwrap());
    paint(
        &mut e,
        vec![Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[0, 0]],
            color: [9, 8, 7, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        }],
    );
    paint(
        &mut e,
        vec![Command::Resize {
            width: 4,
            height: 4,
            scale: true,
        }],
    );
    assert_eq!(e.doc.width, 4);
    assert_eq!(px(&e, 0, 0, 0), [9, 8, 7, 255]);
    assert_eq!(px(&e, 0, 1, 1), [9, 8, 7, 255]);
    assert_eq!(px(&e, 0, 2, 2), [0, 0, 0, 0]);
}

#[test]
fn durations_are_bounded() {
    let mut e = ed(doc8());
    assert!(
        e.apply(
            &[Command::SetDuration {
                frame: 0,
                duration_ms: 5
            }],
            Some(0)
        )
        .is_err()
    );
    assert!(
        e.apply(
            &[Command::AddFrame {
                copy: None,
                duration_ms: 99_999
            }],
            Some(0)
        )
        .is_err()
    );
    assert_eq!(e.revision, 0);
}

#[test]
fn ellipse_filled_and_outline() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::Ellipse {
            frame: 0,
            layer: 0,
            rect: Region {
                x: 0,
                y: 0,
                width: 5,
                height: 5,
            },
            color: [1, 1, 1, 255],
            filled: true,
        }],
    );
    assert_eq!(px(&e, 0, 2, 2), [1, 1, 1, 255]);
    assert_eq!(px(&e, 0, 0, 0), [0, 0, 0, 0]);
    paint(
        &mut e,
        vec![Command::Clear {
            frame: 0,
            layer: 0,
            rect: None,
        }],
    );
    paint(
        &mut e,
        vec![Command::Ellipse {
            frame: 0,
            layer: 0,
            rect: Region {
                x: 0,
                y: 0,
                width: 5,
                height: 5,
            },
            color: [2, 2, 2, 255],
            filled: false,
        }],
    );
    // Outline leaves the interior hollow.
    assert_eq!(px(&e, 0, 2, 2), [0, 0, 0, 0]);
    assert_ne!(px(&e, 0, 2, 0), [0, 0, 0, 0]);
}

#[test]
fn merge_down_combines_layers() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::Rect {
                frame: 0,
                layer: 0,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                color: [0, 0, 255, 255],
                filled: true,
            },
            Command::AddLayer { name: "top".into() },
            Command::Stroke {
                frame: 0,
                layer: 1,
                points: vec![[3, 3]],
                color: [255, 0, 0, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            },
            Command::MergeDown { layer: 1 },
        ],
    );
    assert_eq!(e.doc.layers.len(), 1);
    assert_eq!(px(&e, 0, 3, 3), [255, 0, 0, 255]);
    assert_eq!(px(&e, 0, 0, 0), [0, 0, 255, 255]);
}

#[test]
fn move_layer_reorders_compositing() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::Rect {
                frame: 0,
                layer: 0,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                color: [255, 0, 0, 255],
                filled: true,
            },
            Command::AddLayer { name: "top".into() },
            Command::Rect {
                frame: 0,
                layer: 1,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                color: [0, 0, 255, 255],
                filled: true,
            },
        ],
    );
    assert_eq!(px(&e, 0, 0, 0), [0, 0, 255, 255]);
    paint(&mut e, vec![Command::MoveLayer { layer: 1, to: 0 }]);
    assert_eq!(px(&e, 0, 0, 0), [255, 0, 0, 255]);
}

#[test]
fn alpha_composite_blends_half_black_over_white() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![
            Command::Rect {
                frame: 0,
                layer: 0,
                rect: Region {
                    x: 0,
                    y: 0,
                    width: 8,
                    height: 8,
                },
                color: [255, 255, 255, 255],
                filled: true,
            },
            Command::AddLayer {
                name: "shade".into(),
            },
            Command::Stroke {
                frame: 0,
                layer: 1,
                points: vec![[1, 1]],
                color: [0, 0, 0, 128],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            },
        ],
    );
    let got = px(&e, 0, 1, 1);
    assert_eq!(got[3], 255);
    assert!((got[0] as i16 - 127).abs() <= 1, "got {got:?}");
    assert_eq!(got[0], got[1]);
    assert_eq!(got[1], got[2]);
}

#[test]
fn resize_crop_keeps_overlap_only() {
    let mut e = ed(Document::new("r".into(), 4, 4).unwrap());
    paint(
        &mut e,
        vec![
            Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[0, 0]],
                color: [1, 1, 1, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            },
            Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[3, 3]],
                color: [2, 2, 2, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            },
            Command::Resize {
                width: 2,
                height: 2,
                scale: false,
            },
        ],
    );
    assert_eq!((e.doc.width, e.doc.height), (2, 2));
    assert_eq!(px(&e, 0, 0, 0), [1, 1, 1, 255]);
}

#[test]
fn history_retention_tracks_retained_bytes_not_count() {
    // Tiny snapshots: old count-cap of 100 no longer applies; all fit.
    let mut e = ed(doc8());
    for i in 0..120 {
        paint(
            &mut e,
            vec![Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[i % 8, 0]],
                color: [1, 1, 1, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            }],
        );
    }
    assert_eq!(e.summary()["undo"].as_u64().unwrap(), 120);
    // Large snapshots: 512x512x4 = 1 MiB each, budget 64 MiB -> eviction.
    let mut big = ed(Document::new("b".into(), 512, 512).unwrap());
    for i in 0..80 {
        paint(
            &mut big,
            vec![Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[i % 512, 0]],
                color: [1, 1, 1, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            }],
        );
    }
    let kept = big.summary()["undo"].as_u64().unwrap();
    assert!((1..80).contains(&kept), "kept {kept}");
    // One-step undo still works after eviction pressure.
    let before = big.doc.clone();
    big.undo().unwrap();
    assert_ne!(big.doc, before);
    big.redo().unwrap();
    assert_eq!(big.doc, before);
}

#[test]
fn history_survives_resize_growth() {
    let mut e = ed(doc8());
    paint(
        &mut e,
        vec![Command::Clear {
            frame: 0,
            layer: 0,
            rect: None,
        }],
    );
    paint(
        &mut e,
        vec![Command::Resize {
            width: 1024,
            height: 1024,
            scale: false,
        }],
    );
    for i in 0..20 {
        paint(
            &mut e,
            vec![Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[i, 0]],
                color: [1, 1, 1, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            }],
        );
    }
    // 4 MiB snapshots blow the 64 MiB budget: oldest go, newest stays.
    let kept = e.summary()["undo"].as_u64().unwrap();
    assert!((1..22).contains(&kept), "kept {kept}");
    assert!(e.undo().is_ok());
}

fn combined_bytes(e: &Editor) -> u64 {
    let s = e.summary();
    s["undo_bytes"].as_u64().unwrap() + s["redo_bytes"].as_u64().unwrap()
}

#[test]
fn history_budget_holds_across_resize_undo_redo_storm() {
    let budget = dust::engine::HISTORY_BYTES as u64;
    let mut e = ed(Document::new("b".into(), 512, 512).unwrap()); // ~1 MiB/snapshot
    for i in 0..30 {
        paint(
            &mut e,
            vec![Command::Stroke {
                frame: 0,
                layer: 0,
                points: vec![[(i % 512), 0]],
                color: [1, 1, 1, 255],
                size: 1,
                mirror_x: false,
                mirror_y: false,
            }],
        );
        assert!(combined_bytes(&e) <= budget, "commit {i}");
    }
    for i in 0..10 {
        e.undo().unwrap();
        assert!(combined_bytes(&e) <= budget, "undo {i}");
    }
    for i in 0..5 {
        e.redo().unwrap();
        assert!(combined_bytes(&e) <= budget, "redo {i}");
    }
    paint(
        &mut e,
        vec![Command::Resize {
            width: 1024,
            height: 1024,
            scale: false,
        }],
    );
    assert!(combined_bytes(&e) <= budget, "after resize");
    // Opposite-side pruning never strands the immediate operation.
    e.undo().unwrap();
    e.redo().unwrap();
}

#[test]
fn history_single_snapshot_exception_is_bounded_to_one() {
    // One 4096x4096 snapshot (~64 MiB unique cel bytes) already meets the
    // budget; the exception retains exactly one newest entry, never two.
    let mut e = ed(Document::new("h".into(), 4096, 4096).unwrap());
    paint(
        &mut e,
        vec![Command::Stroke {
            frame: 0,
            layer: 0,
            points: vec![[0, 0]],
            color: [1, 1, 1, 255],
            size: 1,
            mirror_x: false,
            mirror_y: false,
        }],
    );
    let s = e.summary();
    assert_eq!(s["undo"].as_u64().unwrap(), 1);
    assert_eq!(s["redo"].as_u64().unwrap(), 0);
    e.undo().unwrap();
    let s = e.summary();
    assert_eq!(s["undo"].as_u64().unwrap(), 0);
    assert_eq!(s["redo"].as_u64().unwrap(), 1);
    e.redo().unwrap();
    assert_eq!(e.summary()["undo"].as_u64().unwrap(), 1);
}
