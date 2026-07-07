// GPU process — runs as `ferrum-helper --type=gpu`.
//
// Honest scope for the GPU process given the 4-process topology. Across
// process boundaries, OS-level window handles (X11 `xid`, Wayland
// `wl_surface*`, Win32 `HWND`, AppKit `NSView*`) cannot be re-attached
// on every platform — surfman / EGL contexts are tied to the original
// creating thread/process. That means a separate GPU child process
// cannot bind a `WindowRenderingContext` to Main's winit window and
// composite into it. So the GPU process's honest, real role today is:
//
//   1. **Attach to the renderer-owned SHM by os_id** and read the
//      painted RGBA frame bytes it contains.
//   2. **Time the read** and report average milliseconds-per-frame,
//      validating that the cross-process SHM transport is the actual
//      bottleneck (and not just the CPU blit in Main).
//   3. **Acknowledge `GpuCompositeFrame`** with `GpuFramePresented`
//      so Main's run_loop doesn't deadlock on a silent peer.
//
// When Stage 4 (winit-EventLoop-inside-helper + `WindowRenderingContext`
// bound to the OS window directly) lands, this whole process becomes
// redundant and should be removed. Until then, this gives real
// per-frame metrics + visibility into where time is being spent.

use ferrum_ipc_protocol::codec::{deserialize_header, serialize_header};
use ferrum_ipc_protocol::messages::{
    GpuCompositeFramePayload, HandshakeMessage, MessageHeader, MessageType,
};
use ferrum_shm::{ShmChannel, ShmSegmentType};
use ipc_channel::ipc::{self, IpcReceiver, IpcSender};

pub fn run_gpu_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[GPU Node] Starting (SHM profiler).");

    let broker_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;
    broker_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;
    let main_sender = reply_rx.recv()?;
    println!("[GPU Node] Handshake complete, entering GPU profiler loop.");

    let mut frames_processed: u64 = 0;
    let mut total_read_ns: u128 = 0;
    let mut last_report = std::time::Instant::now();

    loop {
        let packet = my_receiver.recv()?;
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            continue;
        }
        let header = match deserialize_header(&packet[..header_size]) {
            Ok(h) => h,
            Err(_) => continue,
        };
        let payload = &packet[header_size..];
        match header.msg_type {
            MessageType::GpuInit => {
                let reply =
                    MessageHeader::new(MessageType::GpuReadyForFrame, header.sequence_id, 0, 0, 0);
                let _ = main_sender.send(serialize_header(&reply).to_vec());
            }
            MessageType::GpuCompositeFrame => {
                let started = std::time::Instant::now();
                // Parse the payload to learn which SHM os_id the
                // renderer just painted into. We mmap it (zero-copy) and
                // sum the bytes to confirm we can actually reach the
                // segment. We do NOT do per-pixel work — the bytes are
                // only there to measure SHM access cost. The eventual
                // compositor would upload this region as a GL texture.
                //
                // The renderer's segment type matches the producer
                // reality, not a "compositor" semantic — so we try the
                // renderer's exact type first (FrameBuffer), then fall
                // through to CompositeResult for backwards compat with
                // older payloads.
                if let Ok(meta) = serde_json::from_slice::<GpuCompositeFramePayload>(payload) {
                    let mut attached = None;
                    for ty in [
                        ShmSegmentType::FrameBuffer {
                            width: 0,
                            height: 0,
                            stride: 0,
                        },
                        ShmSegmentType::CompositeResult,
                    ] {
                        match ShmChannel::attach(&meta.shm_segment_id, ty) {
                            Ok(c) => {
                                attached = Some(c);
                                break;
                            }
                            Err(_) => continue,
                        }
                    }
                    match attached {
                        Some(channel) => {
                            let slice = channel.segment.as_slice();
                            let mut acc: u64 = 0;
                            for chunk in slice.chunks(4096) {
                                for b in chunk {
                                    acc = acc.wrapping_add(*b as u64);
                                }
                            }
                            if frames_processed % 30 == 0 {
                                eprintln!(
                                    "[GPU Node] frame #{} os_id={} bytes={} touch_sum={}",
                                    meta.frame_id,
                                    meta.shm_segment_id,
                                    slice.len(),
                                    acc
                                );
                            }
                        }
                        None => {
                            eprintln!(
                                "[GPU Node] failed to attach SHM {} (any type)",
                                meta.shm_segment_id
                            );
                        }
                    }
                }
                let elapsed = started.elapsed();
                total_read_ns += elapsed.as_nanos();
                frames_processed += 1;

                // Report rolling average every second so we can watch
                // SHM cost in real time.
                if last_report.elapsed() >= std::time::Duration::from_secs(1) {
                    let avg_us = if frames_processed > 0 {
                        (total_read_ns as f64 / frames_processed as f64) / 1000.0
                    } else {
                        0.0
                    };
                    println!(
                        "[GPU Node] frames={} avg_read={:.1}us over last interval",
                        frames_processed, avg_us
                    );
                    last_report = std::time::Instant::now();
                }

                let reply =
                    MessageHeader::new(MessageType::GpuFramePresented, header.sequence_id, 0, 0, 0);
                let _ = main_sender.send(serialize_header(&reply).to_vec());
            }
            MessageType::GpuResize | MessageType::GpuError => {
                // No-op.
            }
            MessageType::Shutdown => {
                let avg_us = if frames_processed > 0 {
                    (total_read_ns as f64 / frames_processed as f64) / 1000.0
                } else {
                    0.0
                };
                println!(
                    "[GPU Node] Shutting down. total_frames={} avg_read={:.1}us",
                    frames_processed, avg_us
                );
                break;
            }
            _ => {}
        }
    }

    Ok(())
}
