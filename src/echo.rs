//! 麦克风和喇叭一起开、喇叭里放的不进麦克风：都用系统自带的回声消除，这样它在念的时候也能听着你（voice.rs）。
//! - macOS：通话用的那套音频单元（FaceTime 也是它），录和放在一个单元里
//! - Windows：系统的语音采集组件，自己开麦克风、自己盯着默认喇叭在放什么
//! - Linux：让 PipeWire / PulseAudio 多开一对「消了回声的」麦克风和喇叭，用完收掉
//!
//! 开不了的退回不消的：喇叭在响时不听。

use std::any::Any;
use std::sync::Arc;

use crate::voice::Shared;

pub use os::{open, ready};

#[cfg(target_os = "macos")]
mod os {
    use coreaudio::audio_unit::audio_format::LinearPcmFlags;
    use coreaudio::audio_unit::render_callback::{Args, data::Interleaved};
    use coreaudio::audio_unit::{AudioUnit, Element, IOType, SampleFormat, Scope, StreamFormat};
    use objc2::{class, msg_send};
    use objc2_foundation::ns_string;

    use super::*;
    use crate::voice::{Horn, Mic};

    /// 录和放得是同一种采样率，不然它不开
    const RATE: u32 = 48000;
    /// kAUVoiceIOProperty_OtherAudioDuckingConfiguration：别的程序的声音压低多少
    const OTHERS: u32 = 2108;
    /// 不看有没有人说话来压；压得最少（kAUVoiceIOOtherAudioDuckingLevelMin）
    #[repr(C)]
    struct Others(u8, u32);

    pub fn open(s: &Arc<Shared>) -> Result<Box<dyn Any>, String> {
        unit(s).map(|u| Box::new(u) as Box<dyn Any>).map_err(|e| e.to_string())
    }

    fn unit(s: &Arc<Shared>) -> Result<AudioUnit, coreaudio::Error> {
        let mut unit = AudioUnit::new_uninitialized(IOType::VoiceProcessingIO)?;
        let pcm = StreamFormat { sample_rate: RATE as f64, sample_format: SampleFormat::F32, flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED, channels: 1 };
        unit.set_stream_format(pcm, Scope::Output, Element::Input)?;
        unit.set_stream_format(pcm, Scope::Input, Element::Output)?;
        // macOS 14 起才有
        let _ = unit.set_property(OTHERS, Scope::Global, Element::Output, Some(&Others(0, 10)));
        let (mut ear, mut mouth) = (Mic::new(s, RATE), Horn::new(s, RATE));
        unit.set_input_callback(move |it: Args<Interleaved<f32>>| {
            ear.give(it.data.buffer, 1);
            Ok(())
        })?;
        unit.set_render_callback(move |it: Args<Interleaved<f32>>| {
            mouth.fill(it.data.buffer, 1);
            Ok(())
        })?;
        unit.initialize()?;
        unit.start()?;
        Ok(unit)
    }

    /// 让用麦克风了没有：系统还在问的时候也是一声不响
    pub fn ready() -> bool {
        let now: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: ns_string!("soun")] };
        now == 3
    }
}

#[cfg(windows)]
mod os {
    use std::mem::ManuallyDrop;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::WAVEFORMATEX;
    use windows::Win32::Media::DxMediaObjects::*;
    use windows::Win32::Media::MediaFoundation::{CWMAudioAEC, FORMAT_WaveFormatEx, MEDIASUBTYPE_PCM, MEDIATYPE_Audio, SINGLE_CHANNEL_AEC};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, StructuredStorage::PROPVARIANT};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::core::{GUID, Interface, Result, implement};

    use super::*;
    use crate::voice::HEARD;

    /// MFPKEY_WMAAECMA_SYSTEM_MODE：一个麦克风，消回声
    const MODE: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x6f52c567_0360_4bd2_9617_ccbf1421c939), pid: 2 };
    /// 一次最多拿这么多字节（100 毫秒）
    const ROOM: usize = HEARD as usize / 10 * 2;

    /// 装声音的
    #[implement(IMediaBuffer)]
    struct Sound {
        room: *mut u8,
        long: Arc<AtomicU32>,
    }

    impl IMediaBuffer_Impl for Sound_Impl {
        fn SetLength(&self, long: u32) -> Result<()> {
            self.long.store(long, Relaxed);
            Ok(())
        }

        fn GetMaxLength(&self) -> Result<u32> {
            Ok(ROOM as u32)
        }

        fn GetBufferAndLength(&self, room: *mut *mut u8, long: *mut u32) -> Result<()> {
            unsafe {
                if !room.is_null() {
                    *room = self.room;
                }
                if !long.is_null() {
                    *long = self.long.load(Relaxed);
                }
            }
            Ok(())
        }
    }

    fn start() -> Result<IMediaObject> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let ear: IMediaObject = CoCreateInstance(&CWMAudioAEC, None, CLSCTX_INPROC_SERVER)?;
            ear.cast::<IPropertyStore>()?.SetValue(&MODE, &PROPVARIANT::from(SINGLE_CHANNEL_AEC.0))?;
            let mut pcm = WAVEFORMATEX { wFormatTag: 1, nChannels: 1, nSamplesPerSec: HEARD, nAvgBytesPerSec: HEARD * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
            let kind = DMO_MEDIA_TYPE {
                majortype: MEDIATYPE_Audio,
                subtype: MEDIASUBTYPE_PCM,
                bFixedSizeSamples: true.into(),
                lSampleSize: 2,
                formattype: FORMAT_WaveFormatEx,
                cbFormat: size_of::<WAVEFORMATEX>() as u32,
                pbFormat: (&raw mut pcm).cast(),
                ..Default::default()
            };
            ear.SetOutputType(0, Some(&kind), 0)?;
            ear.AllocateStreamingResources()?;
            Ok(ear)
        }
    }

    pub fn open(s: &Arc<Shared>) -> std::result::Result<Box<dyn Any>, String> {
        // 喇叭先开着：它要跟着喇叭的钟走
        let mouth = crate::voice::devices(s, false, true)?;
        let (tx, rx) = channel();
        let s = s.clone();
        // 哪个线程建的哪个线程用；mouth 扔了就停
        let (alive, over) = channel::<()>();
        std::thread::spawn(move || {
            let ear = match start() {
                Ok(ear) => ear,
                Err(e) => return drop(tx.send(Err(e.message()))),
            };
            let (mut room, long) = (vec![0u8; ROOM], Arc::new(AtomicU32::new(0)));
            let into: IMediaBuffer = Sound { room: room.as_mut_ptr(), long: long.clone() }.into();
            let _ = tx.send(Ok(()));
            while matches!(over.recv_timeout(Duration::from_millis(10)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
                loop {
                    long.store(0, Relaxed);
                    let mut out = [DMO_OUTPUT_DATA_BUFFER { pBuffer: ManuallyDrop::new(Some(into.clone())), ..Default::default() }];
                    let done = unsafe { ear.ProcessOutput(0, &mut out, &mut 0) };
                    let [mut out] = out;
                    unsafe { ManuallyDrop::drop(&mut out.pBuffer) };
                    if done.is_err() {
                        // 不再给声音：外面等不到就重开
                        return;
                    }
                    let pcm: Vec<i16> = room[..long.load(Relaxed) as usize].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
                    s.hear(&pcm);
                    if out.dwStatus & DMO_OUTPUT_DATA_BUFFERF_INCOMPLETE.0 as u32 == 0 {
                        break;
                    }
                }
            }
        });
        rx.recv().map_err(|e| e.to_string())??;
        Ok(Box::new((mouth, alive)))
    }

    pub fn ready() -> bool {
        true
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    use super::*;
    use crate::voice::{HEARD, SAID, line, pipes};

    const NAME: &str = "edith_voice_";

    fn pactl(args: &[&str]) -> Option<String> {
        let out = crate::net::command("pactl").args(args).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    struct Module(String);

    impl Drop for Module {
        fn drop(&mut self) {
            pactl(&["unload-module", &self.0]);
        }
    }

    /// 上回没来得及收的（程序没了，它还在）：哪几个
    fn left(modules: &str, alive: impl Fn(&str) -> bool) -> Vec<&str> {
        let whose = |l: &str| l.split_once(NAME).map(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("").to_string());
        modules.lines().filter(|l| whose(l).is_some_and(|pid| !alive(&pid))).filter_map(|l| l.split_whitespace().next()).collect()
    }

    pub fn open(s: &Arc<Shared>) -> Result<Box<dyn Any>, String> {
        let modules = pactl(&["list", "short", "modules"]).ok_or("没有 pactl")?;
        for old in left(&modules, |pid| std::path::Path::new("/proc").join(pid).exists()) {
            pactl(&["unload-module", old]);
        }
        let name = |what: &str| format!("{NAME}{}_{what}", std::process::id());
        let (ear, mouth) = (name("ear"), name("mouth"));
        let id = pactl(&["load-module", "module-echo-cancel", "aec_method=webrtc", &format!("source_name={ear}"), &format!("sink_name={mouth}")]).ok_or("开不了 module-echo-cancel")?;
        let module = Module(id);
        let at = |program, rate, device: String| {
            let mut all = line(program, rate);
            all.push(format!("--device={device}"));
            all
        };
        // 先停录放，再收掉它
        Ok(Box::new((pipes(s, Some(&at("parec", HEARD, ear)), Some(&at("pacat", SAID, mouth)))?, module)))
    }

    pub fn ready() -> bool {
        true
    }

    #[test]
    fn finds_what_was_left() {
        let modules = "7\tmodule-null-sink\tsink_name=a\n21\tmodule-echo-cancel\tsource_name=edith_voice_100_ear sink_name=edith_voice_100_mouth\n22\tmodule-echo-cancel\tsource_name=edith_voice_200_ear";
        assert_eq!(left(modules, |pid| pid == "200"), ["21"]);
    }
}
