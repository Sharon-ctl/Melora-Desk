//! WASAPI shared-mode renderer. One thread, event driven: it sleeps while
//! paused, and while playing wakes only when the device wants more audio.

use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::Result as WinResult;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::audio::engine::Shared;

const FLAGS: u32 = 0x0004_0000 /*EVENTCALLBACK*/ | 0x8000_0000 /*AUTOCONVERTPCM*/ | 0x0800_0000 /*SRC_DEFAULT_QUALITY*/;

pub fn spawn(shared: Arc<Shared>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("melora-audio".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            super::util::boost_audio_thread(true);
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            run(&shared);
            unsafe { CoUninitialize() };
        })
        .expect("spawn audio thread")
}

struct Device {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    buffer_frames: u32,
    endpoint_id: String,
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.event);
        }
    }
}

fn open(rate: u32) -> WinResult<Device> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let endpoint_id = endpoint_id(&dev)?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // 200 ms shared buffer: rides out scheduling hiccups on a busy machine.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, FLAGS, 2_000_000, 0, &fmt, None)?;
        let event = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        Ok(Device {
            client,
            render,
            event,
            buffer_frames,
            endpoint_id,
        })
    }
}

/// Copy the endpoint ID and release the COM-allocated string returned by WASAPI.
fn endpoint_id(device: &IMMDevice) -> WinResult<String> {
    unsafe {
        let id = device.GetId()?;
        let value = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.as_ptr().cast()));
        Ok(value)
    }
}

fn default_endpoint_id() -> WinResult<String> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        endpoint_id(&device)
    }
}

/// Fill whatever room the device has. Returns false when the track ended.
fn pump(dev: &Device, shared: &Shared, scratch: &mut Vec<f32>) -> WinResult<()> {
    unsafe {
        let pad = dev.client.GetCurrentPadding()?;
        let room = dev.buffer_frames.saturating_sub(pad);
        if room == 0 {
            return Ok(());
        }
        let ptr = dev.render.GetBuffer(room)? as *mut f32;
        let out = std::slice::from_raw_parts_mut(ptr, room as usize * 2);
        scratch.resize(room as usize * 2, 0.0);
        let got = shared.pop(scratch);
        let n = got.frames * 2;
        let volume = shared.volume();
        for (dst, src) in out[..n].iter_mut().zip(&scratch[..n]) {
            *dst = *src * volume;
        }
        // Hand over only real audio. Padding with silence would delay the
        // moment fresh data (e.g. after a network stall) is heard.
        dev.render.ReleaseBuffer(got.frames as u32, 0)?;
    }
    Ok(())
}

fn run(shared: &Shared) {
    let mut scratch: Vec<f32> = Vec::new();
    let mut dev: Option<(Device, u32)> = None;
    let mut started = false;

    while let Some((rate, _gen)) = shared.wait_playing() {
        // (Re)open when the track's sample rate changed or the device went away.
        if dev.as_ref().map_or(true, |(_, r)| *r != rate) {
            dev = None; // drops (stops) the old one first
            match open(rate) {
                Ok(d) => {
                    dev = Some((d, rate));
                    started = false;
                }
                Err(_) => {
                    // No device (yet). Retry shortly; playback state is kept.
                    thread::sleep(std::time::Duration::from_millis(500));
                    continue;
                }
            }
        }
        let (d, _) = dev.as_ref().unwrap();

        if pump(d, shared, &mut scratch).is_err() {
            dev = None;
            continue;
        }
        if !started {
            if unsafe { d.client.Start() }.is_err() {
                dev = None;
                continue;
            }
            started = true;
        }

        // Run until paused/stopped.
        let mut failed = false;
        let mut last_endpoint_check = Instant::now();
        while shared.is_playing() {
            // Windows does not invalidate an existing shared-mode client when
            // the default output changes. Re-open it against the new endpoint.
            if last_endpoint_check.elapsed() >= Duration::from_secs(1) {
                last_endpoint_check = Instant::now();
                if default_endpoint_id()
                    .is_ok_and(|current| current != d.endpoint_id)
                {
                    failed = true;
                    break;
                }
            }
            // Wake on the device event, or every 100 ms regardless, so audio
            // that arrives after a stall is queued immediately.
            let _ = unsafe { WaitForSingleObject(d.event, 100) };
            if pump(d, shared, &mut scratch).is_err() {
                failed = true;
                break;
            }
        }
        if failed {
            dev = None;
            continue;
        }
        // Paused: stop the stream so the device can idle, then drop buffered audio.
        unsafe {
            let _ = d.client.Stop();
            let _ = d.client.Reset();
        }
        started = false;
    }
}
