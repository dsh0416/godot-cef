//! Benchmarks for software rendering buffer operations.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use software_render::{DestBuffer, PopupBuffer, bgra_to_rgba, composite_popup, prepare_upload};
use std::hint::black_box;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Optimized: precompute strides outside the loop.
fn composite_popup_chunks(dst: &mut DestBuffer, popup: &PopupBuffer) {
    let start_x = popup.x.max(0) as u32;
    let start_y = popup.y.max(0) as u32;

    let skip_x = if popup.x < 0 { (-popup.x) as u32 } else { 0 };
    let skip_y = if popup.y < 0 { (-popup.y) as u32 } else { 0 };

    let visible_width = (popup.width.saturating_sub(skip_x)).min(dst.width.saturating_sub(start_x));
    let visible_height =
        (popup.height.saturating_sub(skip_y)).min(dst.height.saturating_sub(start_y));

    if visible_width == 0 || visible_height == 0 {
        return;
    }

    let copy_bytes = (visible_width * 4) as usize;
    let src_row_stride = (popup.width * 4) as usize;
    let dst_row_stride = (dst.width * 4) as usize;

    let src_start = ((skip_y * popup.width + skip_x) * 4) as usize;
    let dst_start = ((start_y * dst.width + start_x) * 4) as usize;

    for row in 0..visible_height as usize {
        let src_offset = src_start + row * src_row_stride;
        let dst_offset = dst_start + row * dst_row_stride;

        if src_offset + copy_bytes <= popup.data.len() && dst_offset + copy_bytes <= dst.data.len()
        {
            dst.data[dst_offset..dst_offset + copy_bytes]
                .copy_from_slice(&popup.data[src_offset..src_offset + copy_bytes]);
        }
    }
}

fn create_test_buffers(
    dst_width: u32,
    dst_height: u32,
    popup_width: u32,
    popup_height: u32,
) -> (Vec<u8>, Vec<u8>) {
    let dst_size = (dst_width * dst_height * 4) as usize;
    let popup_size = (popup_width * popup_height * 4) as usize;

    let dst_buffer: Vec<u8> = (0..dst_size).map(|i| (i % 256) as u8).collect();
    let popup_buffer: Vec<u8> = (0..popup_size).map(|i| ((i * 7) % 256) as u8).collect();

    (dst_buffer, popup_buffer)
}

fn bench_buffer_clone(c: &mut Criterion) {
    let mut group = c.benchmark_group("buffer_clone");

    // Common resolutions: 720p, 1080p, 1440p, 4K
    let resolutions = [
        (1280, 720, "720p"),
        (1920, 1080, "1080p"),
        (2560, 1440, "1440p"),
        (3840, 2160, "4K"),
    ];

    for (width, height, name) in resolutions {
        let buffer_size = (width * height * 4) as u64;
        group.throughput(Throughput::Bytes(buffer_size));

        let (buffer, _) = create_test_buffers(width, height, 0, 0);

        group.bench_with_input(BenchmarkId::new("clone", name), &buffer, |b, buffer| {
            b.iter(|| {
                let cloned = black_box(buffer.clone());
                black_box(cloned)
            })
        });
    }

    group.finish();
}

fn bench_composite_popup(c: &mut Criterion) {
    let mut group = c.benchmark_group("composite_popup");

    // Test with 1080p destination and various popup sizes
    let dst_width = 1920u32;
    let dst_height = 1080u32;

    // Typical popup sizes (dropdowns, menus, tooltips)
    let popup_sizes = [
        (200, 300, "small_dropdown"),
        (400, 500, "medium_menu"),
        (800, 600, "large_dialog"),
        (300, 40, "wide_autocomplete"),
    ];

    for (popup_width, popup_height, name) in popup_sizes {
        let popup_bytes = (popup_width * popup_height * 4) as u64;
        group.throughput(Throughput::Bytes(popup_bytes));

        let (mut dst_buffer, popup_buffer) =
            create_test_buffers(dst_width, dst_height, popup_width, popup_height);

        // Popup positioned in center
        let popup_x = ((dst_width - popup_width) / 2) as i32;
        let popup_y = ((dst_height - popup_height) / 2) as i32;

        group.bench_with_input(
            BenchmarkId::new("baseline", name),
            &popup_buffer,
            |b, popup_data| {
                b.iter(|| {
                    let mut dst = DestBuffer {
                        data: &mut dst_buffer,
                        width: dst_width,
                        height: dst_height,
                    };
                    let popup = PopupBuffer {
                        data: popup_data,
                        width: popup_width,
                        height: popup_height,
                        x: popup_x,
                        y: popup_y,
                    };
                    composite_popup(black_box(&mut dst), black_box(&popup));
                })
            },
        );

        let (mut dst_buffer2, _) =
            create_test_buffers(dst_width, dst_height, popup_width, popup_height);

        group.bench_with_input(
            BenchmarkId::new("chunks", name),
            &popup_buffer,
            |b, popup_data| {
                b.iter(|| {
                    let mut dst = DestBuffer {
                        data: &mut dst_buffer2,
                        width: dst_width,
                        height: dst_height,
                    };
                    let popup = PopupBuffer {
                        data: popup_data,
                        width: popup_width,
                        height: popup_height,
                        x: popup_x,
                        y: popup_y,
                    };
                    composite_popup_chunks(black_box(&mut dst), black_box(&popup));
                })
            },
        );
    }

    group.finish();
}

fn bench_composite_popup_edge_cases(c: &mut Criterion) {
    let mut group = c.benchmark_group("composite_popup_edge_cases");

    let dst_width = 1920u32;
    let dst_height = 1080u32;
    let popup_width = 400u32;
    let popup_height = 300u32;

    let (mut dst_buffer, popup_buffer) =
        create_test_buffers(dst_width, dst_height, popup_width, popup_height);

    // Popup partially off-screen (negative x, y)
    let test_cases = [
        (-100, -50, "partial_top_left"),
        (1700, 900, "partial_bottom_right"),
        (0, 0, "at_origin"),
        (760, 390, "centered"),
    ];

    for (popup_x, popup_y, name) in test_cases {
        group.bench_with_input(
            BenchmarkId::new("baseline", name),
            &popup_buffer,
            |b, popup_data| {
                b.iter(|| {
                    let mut dst = DestBuffer {
                        data: &mut dst_buffer,
                        width: dst_width,
                        height: dst_height,
                    };
                    let popup = PopupBuffer {
                        data: popup_data,
                        width: popup_width,
                        height: popup_height,
                        x: popup_x,
                        y: popup_y,
                    };
                    composite_popup(black_box(&mut dst), black_box(&popup));
                })
            },
        );
    }

    group.finish();
}

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

const MENU_WIDTH: u32 = 300;
const MENU_HEIGHT: u32 = 200;

fn menu(data: &[u8]) -> PopupBuffer<'_> {
    PopupBuffer {
        data,
        width: MENU_WIDTH,
        height: MENU_HEIGHT,
        x: 100,
        y: 100,
    }
}

/// One view paint through CPU upload staging, with an already painted RGBA popup
/// when visible. A fresh Vec models the copy into PackedByteArray. This excludes
/// Godot Image creation, texture upload, GPU work and thread contention.
/// Throughput counts input BGRA bytes. The untimed check also reports cumulative
/// pixel buffer capacities allocated per iteration, excluding Arc and allocator
/// metadata, pre-existing inputs and retained buffers from earlier iterations.
fn bench_full_update_cycle(c: &mut Criterion) {
    let mut group = c.benchmark_group("full_update_cycle");

    for (width, height, name) in [
        (1920, 1080, "1080p"),
        (2560, 1440, "1440p"),
        (3840, 2160, "4K"),
    ] {
        let (bgra, popup) = create_test_buffers(width, height, MENU_WIDTH, MENU_HEIGHT);
        group.throughput(Throughput::Bytes(bgra.len() as u64));
        let popup = Mutex::new(Arc::new(popup));

        for (visible, case) in [(false, "without_popup"), (true, "with_popup")] {
            let legacy_view = Mutex::new(Vec::new());
            let snapshot_view = Mutex::new(Arc::new(Vec::new()));

            let locked_clone = || {
                let rgba = bgra_to_rgba(black_box(&bgra));
                *lock(&legacy_view) = rgba;
                let frame = lock(&legacy_view);
                let mut pixels = frame.clone();
                let mut allocated = frame.capacity() + pixels.capacity();
                if visible {
                    let overlay = lock(&popup).as_ref().clone();
                    allocated += overlay.capacity();
                    composite_popup(
                        &mut DestBuffer {
                            data: &mut pixels,
                            width,
                            height,
                        },
                        &menu(&overlay),
                    );
                }
                let upload = black_box(pixels.as_slice()).to_vec();
                drop(frame);
                (allocated + upload.capacity(), upload)
            };

            let snapshot = || {
                let rgba = Arc::new(bgra_to_rgba(black_box(&bgra)));
                let previous = std::mem::replace(&mut *lock(&snapshot_view), rgba);
                drop(previous);
                let frame = Arc::clone(&lock(&snapshot_view));
                let overlay = visible.then(|| Arc::clone(&lock(&popup)));
                let popup = overlay.as_ref().map(|data| menu(data));
                let mut allocated = frame.capacity();
                let pixels = prepare_upload(frame, width, height, popup.as_ref());
                if visible {
                    allocated += pixels.capacity();
                }
                let upload = black_box(pixels.as_slice()).to_vec();
                (allocated + upload.capacity(), upload)
            };

            {
                let (old_bytes, reference) = locked_clone();
                let (new_bytes, result) = snapshot();
                assert_eq!(reference, result);
                eprintln!(
                    "{name}/{case} pixel allocation bytes: locked_clone={old_bytes}, snapshot={new_bytes}"
                );
            }
            group.bench_function(
                BenchmarkId::new(format!("locked_clone_{case}"), name),
                |b| b.iter(locked_clone),
            );
            group.bench_function(BenchmarkId::new(format!("snapshot_{case}"), name), |b| {
                b.iter(snapshot)
            });
        }
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_buffer_clone,
    bench_composite_popup,
    bench_composite_popup_edge_cases,
    bench_full_update_cycle,
);

criterion_main!(benches);
