//! Microphones and speakers through PulseAudio (and PipeWire via pipewire-pulse).
//! Everything is 48 kHz mono float32 in 20 ms frames; the server converts to
//! and from the hardware format.

use super::{Device, Devices, OnFrame, Pull, Stream};
use crate::codec::{FRAME, SAMPLE_RATE};
use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::{Context, FlagSet as ContextFlagSet, State as ContextState};
use libpulse_binding::def::BufferAttr;
use libpulse_binding::mainloop::standard::{IterateResult, Mainloop};
use libpulse_binding::operation::State as OpState;
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::Direction;
use libpulse_simple_binding::Simple;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FRAME_BYTES: usize = FRAME * std::mem::size_of::<f32>();
const APP_NAME: &str = "SteamOxide";
const STREAM_NAME: &str = "Voice chat";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

fn sample_spec() -> Spec {
    Spec {
        format: Format::F32le,
        channels: 1,
        rate: SAMPLE_RATE,
    }
}

fn samples_to_bytes(samples: &[f32], out: &mut [u8]) {
    for (dst, &s) in out.chunks_exact_mut(4).zip(samples) {
        dst.copy_from_slice(&s.to_le_bytes());
    }
}

fn bytes_to_samples(bytes: &[u8], out: &mut [f32]) {
    for (dst, chunk) in out.iter_mut().zip(bytes.chunks_exact(4)) {
        *dst = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
}

fn display_name(description: Option<&str>, id: &str) -> String {
    match description {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => id.to_string(),
    }
}

fn step(ml: &mut Mainloop) -> Result<(), String> {
    match ml.iterate(false) {
        IterateResult::Success(0) => {
            std::thread::sleep(Duration::from_millis(5));
            Ok(())
        }
        IterateResult::Success(_) => Ok(()),
        IterateResult::Quit(code) => Err(format!("PulseAudio mainloop quit ({})", code.0)),
        IterateResult::Err(err) => Err(format!("PulseAudio mainloop error: {err}")),
    }
}

pub fn devices() -> Result<Devices, String> {
    let mut mainloop =
        Mainloop::new().ok_or_else(|| "Failed to create PulseAudio mainloop".to_string())?;
    let mut context = Context::new(&mainloop, APP_NAME)
        .ok_or_else(|| "Failed to create PulseAudio context".to_string())?;
    context
        .connect(None, ContextFlagSet::NOAUTOSPAWN, None)
        .map_err(|e| format!("Failed to connect to audio server: {e}"))?;

    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        if Instant::now() >= deadline {
            context.disconnect();
            return Err("Timed out connecting to audio server".into());
        }
        step(&mut mainloop)?;
        match context.get_state() {
            ContextState::Ready => break,
            ContextState::Failed | ContextState::Terminated => {
                return Err("Audio server connection failed".into());
            }
            _ => {}
        }
    }

    let intro = context.introspect();
    let inputs: Rc<RefCell<Vec<Device>>> = Rc::new(RefCell::new(Vec::new()));
    let inputs_cb = inputs.clone();
    let src_op = intro.get_source_info_list(move |res| {
        if let ListResult::Item(info) = res {
            // Skip sink monitor sources so speaker loopbacks do not appear as microphones.
            if info.monitor_of_sink.is_some() {
                return;
            }
            if let Some(id) = info.name.as_deref() {
                let name = display_name(info.description.as_deref(), id);
                inputs_cb.borrow_mut().push(Device {
                    id: id.to_string(),
                    name,
                });
            }
        }
    });

    while src_op.get_state() == OpState::Running {
        if Instant::now() >= deadline {
            break;
        }
        step(&mut mainloop)?;
    }

    let outputs: Rc<RefCell<Vec<Device>>> = Rc::new(RefCell::new(Vec::new()));
    let outputs_cb = outputs.clone();
    let sink_op = intro.get_sink_info_list(move |res| {
        if let ListResult::Item(info) = res
            && let Some(id) = info.name.as_deref()
        {
            let name = display_name(info.description.as_deref(), id);
            outputs_cb.borrow_mut().push(Device {
                id: id.to_string(),
                name,
            });
        }
    });

    while sink_op.get_state() == OpState::Running {
        if Instant::now() >= deadline {
            break;
        }
        step(&mut mainloop)?;
    }

    context.disconnect();
    let result = Devices {
        inputs: inputs.borrow().clone(),
        outputs: outputs.borrow().clone(),
    };
    Ok(result)
}

struct StreamHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stream for StreamHandle {}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn open_simple(
    direction: Direction,
    device: Option<&str>,
    attr: &BufferAttr,
) -> Result<Simple, String> {
    let spec = sample_spec();
    if let Some(dev) = device {
        match Simple::new(
            None,
            APP_NAME,
            direction,
            Some(dev),
            STREAM_NAME,
            &spec,
            None,
            Some(attr),
        ) {
            Ok(s) => return Ok(s),
            Err(e) => {
                tracing::info!("voice: chosen audio device unavailable ({e}), using default");
            }
        }
    }
    Simple::new(
        None,
        APP_NAME,
        direction,
        None,
        STREAM_NAME,
        &spec,
        None,
        Some(attr),
    )
    .map_err(|e| format!("Failed to open audio stream: {e}"))
}

fn spawn(
    name: &'static str,
    run: impl FnOnce(Arc<AtomicBool>, mpsc::Sender<Result<(), String>>) + Send + 'static,
) -> Result<Box<dyn Stream>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = mpsc::channel();
    let flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || run(flag, ready_tx))
        .map_err(|e| format!("Failed to start audio thread: {e}"))?;
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(Box::new(StreamHandle {
            stop,
            thread: Some(thread),
        })),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err("Audio thread stopped unexpectedly".into())
        }
    }
}

pub fn open_input(device: Option<&str>, mut on_frame: OnFrame) -> Result<Box<dyn Stream>, String> {
    let device = device.map(str::to_string);
    spawn("voice-mic", move |stop, ready| {
        let attr = BufferAttr {
            maxlength: u32::MAX,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: FRAME_BYTES as u32,
        };
        let simple = match open_simple(Direction::Record, device.as_deref(), &attr) {
            Ok(s) => {
                let _ = ready.send(Ok(()));
                s
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let mut bytes = [0u8; FRAME_BYTES];
        let mut samples = [0f32; FRAME];
        while !stop.load(Ordering::Relaxed) {
            if let Err(e) = simple.read(&mut bytes) {
                tracing::warn!("voice: microphone stopped: {e}");
                break;
            }
            bytes_to_samples(&bytes, &mut samples);
            on_frame(&samples);
        }
    })
}

pub fn open_output(device: Option<&str>, mut pull: Pull) -> Result<Box<dyn Stream>, String> {
    let device = device.map(str::to_string);
    spawn("voice-speakers", move |stop, ready| {
        let attr = BufferAttr {
            maxlength: u32::MAX,
            tlength: (FRAME_BYTES * 3) as u32,
            prebuf: u32::MAX,
            minreq: FRAME_BYTES as u32,
            fragsize: u32::MAX,
        };
        let simple = match open_simple(Direction::Playback, device.as_deref(), &attr) {
            Ok(s) => {
                let _ = ready.send(Ok(()));
                s
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let mut samples = [0f32; FRAME];
        let mut bytes = [0u8; FRAME_BYTES];
        while !stop.load(Ordering::Relaxed) {
            pull(&mut samples);
            samples_to_bytes(&samples, &mut bytes);
            if let Err(e) = simple.write(&bytes) {
                tracing::warn!("voice: speakers stopped: {e}");
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_byte_roundtrip_preserves_samples() {
        let mut src = [0f32; FRAME];
        for (i, s) in src.iter_mut().enumerate() {
            *s = (i as f32 / FRAME as f32) * 2.0 - 1.0;
        }
        let mut bytes = [0u8; FRAME_BYTES];
        let mut dst = [0f32; FRAME];
        samples_to_bytes(&src, &mut bytes);
        bytes_to_samples(&bytes, &mut dst);
        assert_eq!(src, dst);
    }

    #[test]
    fn display_name_falls_back_to_id() {
        assert_eq!(display_name(Some("Built-in Mic"), "src0"), "Built-in Mic");
        assert_eq!(display_name(Some(""), "src0"), "src0");
        assert_eq!(display_name(None, "src0"), "src0");
    }
}
