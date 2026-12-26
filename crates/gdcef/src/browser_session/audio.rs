//! One Godot playback consumer and one CEF audio producer per browser.
//! Keep the producer's bounded queue intact until Godot accepts a whole batch.

use crate::browser::{AudioPacket, AudioPacketQueue};
use godot::classes::AudioStreamGeneratorPlayback;
use godot::prelude::*;
use std::sync::Arc;

pub(super) fn push_audio_to_playback(
    queue: &AudioPacketQueue,
    mut playback: Gd<AudioStreamGeneratorPlayback>,
) -> i32 {
    push_available(queue, playback.get_frames_available(), |batch| {
        let mut packed = PackedVector2Array::new();
        packed.resize(batch.frames as usize);
        for (dst, frame) in packed.as_mut_slice().iter_mut().zip(batch.stereo_frames()) {
            *dst = frame;
        }
        playback.push_buffer(&packed)
    })
}

struct Batch {
    // Immutable sample storage and the number of frames to submit from each packet.
    packets: Vec<(AudioPacket, i32)>,
    frames: i32,
}

impl Batch {
    fn stereo_frames(&self) -> impl Iterator<Item = Vector2> {
        self.packets.iter().flat_map(|(packet, take)| {
            // The data always contains the original packet. A previous push may
            // have consumed its prefix, leaving only the final 'frames' pairs.
            let start = packet.data.len() - 2 * packet.frames as usize;
            packet.data[start..]
                .as_chunks::<2>()
                .0
                .iter()
                .take(*take as usize)
                .map(|pair| Vector2::new(pair[0], pair[1]))
        })
    }
}

fn push_available(
    queue: &AudioPacketQueue,
    available: i32,
    push: impl FnOnce(&Batch) -> bool,
) -> i32 {
    if available <= 0 {
        return 0;
    }
    let batch = {
        let Ok(queue) = queue.lock() else {
            return 0;
        };
        let mut packets = Vec::with_capacity(queue.len());
        let mut frames = 0;
        for packet in queue.iter() {
            let take = packet.frames.min(available - frames);
            packets.push((packet.clone(), take));
            frames += take;
            if frames == available {
                break;
            }
        }
        Batch { packets, frames }
    };

    // Building the PackedVector2Array and calling Godot both happen without
    // the queue lock. A full or rejected buffer consumes no frames.
    if batch.frames == 0 || !push(&batch) {
        return 0;
    }
    if let Ok(mut queue) = queue.lock() {
        for (packet, take) in &batch.packets {
            // Overflow may have evicted a prefix or stream stop may have
            // cleared the queue. Never restore stale audio or consume new data.
            if let Some(front) = queue.front_mut()
                && Arc::ptr_eq(&front.data, &packet.data)
            {
                front.frames -= take;
                if front.frames == 0 {
                    queue.pop_front();
                }
            }
        }
    }
    batch.frames
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn packet(samples: &[f32]) -> AudioPacket {
        AudioPacket {
            data: Arc::new(samples.iter().flat_map(|&s| [s, -s]).collect()),
            frames: samples.len() as i32,
            pts: 0,
        }
    }

    fn queue() -> AudioPacketQueue {
        Arc::new(Mutex::new([packet(&[1., 2.]), packet(&[3., 4.])].into()))
    }

    fn check_frames(batch: &Batch, samples: &[f32]) {
        assert_eq!(batch.frames as usize, samples.len());
        assert!(
            batch
                .stereo_frames()
                .eq(samples.iter().map(|&s| Vector2::new(s, -s)))
        );
    }

    #[test]
    fn partial_batch_resumes_with_the_unplayed_stereo_pair() {
        let queue = queue();
        let pushed = push_available(&queue, 3, |batch| {
            assert!(queue.try_lock().is_ok());
            check_frames(batch, &[1., 2., 3.]);
            true
        });
        assert_eq!(pushed, 3);
        assert_eq!(
            push_available(&queue, 10, |batch| {
                check_frames(batch, &[4.]);
                true
            }),
            1
        );
        assert!(queue.try_lock().is_ok_and(|queue| queue.is_empty()));
    }

    #[test]
    fn full_or_rejected_playback_preserves_the_queue() {
        let queue = queue();
        let mut calls = 0;
        for available in [0, 3] {
            assert_eq!(
                push_available(&queue, available, |_| {
                    calls += 1;
                    false
                }),
                0
            );
        }
        assert_eq!(calls, 1);
        assert_eq!(
            push_available(&queue, 4, |batch| {
                check_frames(batch, &[1., 2., 3., 4.]);
                true
            }),
            4
        );
    }

    #[test]
    fn overflow_during_push_keeps_new_arrivals_and_acknowledges_only_surviving_frames() {
        for accepted in [false, true] {
            let queue = queue();
            let pushed = push_available(&queue, 3, |_| {
                // Model the producer's drop-oldest policy with a two-packet limit.
                let mut queue = queue.try_lock().unwrap_or_else(|_| unreachable!());
                queue.pop_front();
                queue.push_back(packet(&[5.]));
                accepted
            });
            assert_eq!(pushed, if accepted { 3 } else { 0 });
            assert!(queue.try_lock().is_ok_and(|queue| queue.len() == 2));
            let expected: &[f32] = if accepted { &[4., 5.] } else { &[3., 4., 5.] };
            assert_eq!(
                push_available(&queue, 10, |batch| {
                    check_frames(batch, expected);
                    true
                }),
                expected.len() as i32
            );
        }
    }

    #[test]
    fn stream_restart_during_push_preserves_only_the_new_stream() {
        for accepted in [false, true] {
            let queue = queue();
            push_available(&queue, 1, |_| {
                let mut queue = queue.try_lock().unwrap_or_else(|_| unreachable!());
                queue.clear();
                queue.push_back(packet(&[6.]));
                accepted
            });
            assert_eq!(
                push_available(&queue, 10, |batch| {
                    check_frames(batch, &[6.]);
                    true
                }),
                1
            );
        }
    }
}
