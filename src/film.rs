//! 视频的画面：一张张按时间解出来，声音在 player.rs 里放、画面跟着它走。
//! 用系统自己的解码：macOS AVFoundation、Windows Media Foundation，Linux 用装着的 ffmpeg。开不了的交给系统的程序。

use std::path::Path;

/// 一张画面：第几秒的、多大、RGBA
pub struct Frame {
    pub at: f64,
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

/// 从头（或者跳到的地方）一张接一张往后
pub struct Reel {
    from: os::Reel,
    /// 一共几秒，不知道是 0
    pub long: f64,
    /// 里面还有声音
    pub sound: bool,
}

impl Reel {
    /// most：最宽最高多少，大的缩着解
    pub fn open(path: &Path, most: (u32, u32)) -> Result<Reel, String> {
        Reel::start(path, most, false)
    }

    fn start(path: &Path, most: (u32, u32), one: bool) -> Result<Reel, String> {
        let from = os::Reel::open(path, most, one)?;
        Ok(Reel { long: from.long, sound: from.sound, from })
    }

    /// 下一张；没有了是 None
    pub fn next(&mut self) -> Option<Frame> {
        self.from.next()
    }

    pub fn seek(&mut self, at: f64) -> Result<(), String> {
        self.from.seek(at.max(0.0))
    }
}

/// 第一张。不往后多读：后面的可能还没有
pub fn poster(path: &Path, most: (u32, u32)) -> Option<Frame> {
    Reel::start(path, most, true).ok()?.next()
}

/// 开头、结尾各要多少就够露出第一张：第一张在最前面，说明有些什么的那段不是在最前就是在最后
pub const END: usize = 1 << 20;
/// 再大的不露了：在这台得占住一样大的地方
pub const HUGE: usize = 300 << 20;

/// 那台机器上的，只拿了头尾两截：中间空着，照原来那么大摆好再解
pub fn of_ends(name: &str, size: usize, ends: &[u8], most: (u32, u32)) -> Option<Frame> {
    use std::io::{Seek, SeekFrom, Write};
    let path = std::env::temp_dir().join(format!("edith-{}", crate::proto::new_id())).with_extension(Path::new(name).extension()?);
    let write = || {
        let (head, tail) = ends.split_at(ends.len().min(END));
        let mut file = std::fs::File::create(&path)?;
        file.set_len(size as u64)?;
        file.write_all(head)?;
        file.seek(SeekFrom::Start((size - tail.len()) as u64))?;
        file.write_all(tail)
    };
    let done: std::io::Result<()> = write();
    let frame = done.ok().and_then(|()| poster(&path, most));
    let _ = std::fs::remove_file(&path);
    frame
}

/// 缩到放得下，宽高都是双数（解码器要的）
#[cfg(any(test, target_os = "macos", windows))]
fn within(w: f64, h: f64, most: (u32, u32)) -> (u32, u32) {
    let by = (most.0 as f64 / w).min(most.1 as f64 / h).min(1.0);
    let even = |v: f64| ((v * by / 2.0).round() as u32).max(1) * 2;
    (even(w), even(h))
}

/// 一行行挑出来：每行后面多出来的不要，BGRA 换成 RGBA
#[cfg(any(target_os = "macos", windows))]
fn rgba(from: &[u8], row: usize, w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for line in from.chunks(row).take(h as usize) {
        out.extend(line[..w as usize * 4].as_chunks::<4>().0.iter().flat_map(|&[b, g, r, _]| [r, g, b, 255]));
    }
    out
}

#[cfg(target_os = "macos")]
mod os {
    use super::Frame;
    use objc2::encode::{Encode, Encoding, RefEncode};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::{NSArray, NSError, NSString, NSURL};
    use std::ffi::c_void;
    use std::path::Path;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Time {
        value: i64,
        scale: i32,
        flags: u32,
        epoch: i64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Range {
        start: Time,
        long: Time,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        w: f64,
        h: f64,
    }

    /// 横着拍的转过来：[a b c d tx ty]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Turn([f64; 6]);

    /// CMSampleBuffer
    #[repr(C)]
    struct Sample([u8; 0]);

    unsafe impl RefEncode for Sample {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("opaqueCMSampleBuffer", &[]));
    }
    unsafe impl Encode for Time {
        const ENCODING: Encoding = Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
    }
    unsafe impl Encode for Range {
        const ENCODING: Encoding = Encoding::Struct("?", &[Time::ENCODING, Time::ENCODING]);
    }
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for Turn {
        const ENCODING: Encoding = Encoding::Struct("CGAffineTransform", &[f64::ENCODING; 6]);
    }

    impl Time {
        /// 一直到完
        const END: Time = Time { value: 0, scale: 0, flags: 5, epoch: 0 };

        fn new(at: f64) -> Time {
            Time { value: (at * 600.0).round() as i64, scale: 600, flags: 1, epoch: 0 }
        }

        fn seconds(self) -> f64 {
            if self.flags & 1 == 1 && self.scale > 0 { self.value as f64 / self.scale as f64 } else { 0.0 }
        }
    }

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeVideo: &'static NSString;
        static AVMediaTypeAudio: &'static NSString;
    }

    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {
        fn CMSampleBufferGetImageBuffer(sample: *const Sample) -> *mut c_void;
        fn CMSampleBufferGetPresentationTimeStamp(sample: *const Sample) -> Time;
    }

    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        static kCVPixelBufferPixelFormatTypeKey: &'static NSString;
        static kCVPixelBufferWidthKey: &'static NSString;
        static kCVPixelBufferHeightKey: &'static NSString;
        fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
        fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
        fn CVPixelBufferGetBaseAddress(buffer: *mut c_void) -> *const u8;
        fn CVPixelBufferGetBytesPerRow(buffer: *mut c_void) -> usize;
        fn CVPixelBufferGetWidth(buffer: *mut c_void) -> usize;
        fn CVPixelBufferGetHeight(buffer: *mut c_void) -> usize;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(what: *const c_void);
    }

    pub struct Reel {
        asset: Retained<AnyObject>,
        track: Retained<AnyObject>,
        settings: Retained<AnyObject>,
        /// 转几个直角（顺时针）
        turns: u8,
        reading: Option<(Retained<AnyObject>, Retained<AnyObject>)>,
        pub long: f64,
        pub sound: bool,
        one: bool,
    }

    impl Reel {
        pub fn open(path: &Path, most: (u32, u32), one: bool) -> Result<Reel, String> {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let none: Option<&AnyObject> = None;
            // SAFETY: AVFoundation 的这几样哪个线程都能用，Reel 只在一个线程里
            unsafe {
                let asset: Retained<AnyObject> = msg_send![class!(AVURLAsset), URLAssetWithURL: &*url, options: none];
                let tracks: Retained<NSArray<AnyObject>> = msg_send![&asset, tracksWithMediaType: AVMediaTypeVideo];
                let track = tracks.firstObject().ok_or("这个文件里没有画面")?;
                let sounds: Retained<NSArray<AnyObject>> = msg_send![&asset, tracksWithMediaType: AVMediaTypeAudio];
                let (size, turn, long): (Size, Turn, Time) = (msg_send![&track, naturalSize], msg_send![&track, preferredTransform], msg_send![&asset, duration]);
                let turns = match turn.0 {
                    [a, b, ..] if a.abs() < 0.5 => if b > 0.0 { 1 } else { 3 },
                    [a, ..] if a < 0.0 => 2,
                    _ => 0,
                };
                let most = if turns % 2 == 1 { (most.1, most.0) } else { most };
                if size.w < 1.0 || size.h < 1.0 {
                    return Err("画面是空的".into());
                }
                let (w, h) = super::within(size.w, size.h, most);
                let settings: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), dictionary];
                // 'BGRA'
                for (key, value) in [(kCVPixelBufferPixelFormatTypeKey, 0x42475241u32), (kCVPixelBufferWidthKey, w), (kCVPixelBufferHeightKey, h)] {
                    let value: Retained<AnyObject> = msg_send![class!(NSNumber), numberWithUnsignedInt: value];
                    let _: () = msg_send![&settings, setObject: &*value, forKey: key];
                }
                let mut reel = Reel { asset, track, settings, turns, reading: None, long: long.seconds(), sound: !sounds.is_empty(), one };
                reel.seek(0.0)?;
                Ok(reel)
            }
        }

        /// 读到哪算哪，不能倒回去：跳就重新开一个
        pub fn seek(&mut self, at: f64) -> Result<(), String> {
            self.reading = None;
            // SAFETY: 同上；这几样的参数类型照 AVAssetReader.h
            unsafe {
                let reader: Result<Retained<AnyObject>, Retained<NSError>> = msg_send![class!(AVAssetReader), assetReaderWithAsset: &*self.asset, error: _];
                let reader = reader.map_err(|e| e.localizedDescription().to_string())?;
                let output: Retained<AnyObject> = msg_send![class!(AVAssetReaderTrackOutput), assetReaderTrackOutputWithTrack: &*self.track, outputSettings: &*self.settings];
                let _: () = msg_send![&output, setAlwaysCopiesSampleData: Bool::NO];
                let can: Bool = msg_send![&reader, canAddOutput: &*output];
                if !can.as_bool() {
                    return Err("这种画面解不了".into());
                }
                let _: () = msg_send![&reader, addOutput: &*output];
                let long = if self.one { Time::new(0.02) } else { Time::END };
                let _: () = msg_send![&reader, setTimeRange: Range { start: Time::new(at), long }];
                let ok: Bool = msg_send![&reader, startReading];
                if !ok.as_bool() {
                    let error: Option<Retained<NSError>> = msg_send![&reader, error];
                    return Err(error.map_or("开不了".into(), |e| e.localizedDescription().to_string()));
                }
                self.reading = Some((reader, output));
            }
            Ok(())
        }

        pub fn next(&mut self) -> Option<Frame> {
            let (_, output) = self.reading.as_ref()?;
            loop {
                // SAFETY: copy 出来的归这里，用完放掉；锁着的时候才读
                let frame = unsafe {
                    let sample: *mut Sample = msg_send![output, copyNextSampleBuffer];
                    if sample.is_null() {
                        return None;
                    }
                    let (image, at) = (CMSampleBufferGetImageBuffer(sample), CMSampleBufferGetPresentationTimeStamp(sample).seconds());
                    let mut frame = None;
                    if !image.is_null() && CVPixelBufferLockBaseAddress(image, 1) == 0 {
                        let (base, row) = (CVPixelBufferGetBaseAddress(image), CVPixelBufferGetBytesPerRow(image));
                        let (w, h) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
                        if !base.is_null() {
                            let pixels = super::rgba(std::slice::from_raw_parts(base, row * h), row, w as u32, h as u32);
                            frame = Some(Frame { at, w: w as u32, h: h as u32, pixels });
                        }
                        CVPixelBufferUnlockBaseAddress(image, 1);
                    }
                    CFRelease(sample.cast());
                    frame
                };
                if let Some(frame) = frame {
                    return Some(turned(frame, self.turns));
                }
            }
        }
    }

    /// 手机竖着拍的：存的是横的，照记着的转过来
    fn turned(f: Frame, turns: u8) -> Frame {
        let at = f.at;
        let Some(image) = image::RgbaImage::from_raw(f.w, f.h, f.pixels) else { return Frame { at, w: 0, h: 0, pixels: Vec::new() } };
        let image = match turns {
            1 => image::imageops::rotate90(&image),
            2 => image::imageops::rotate180(&image),
            3 => image::imageops::rotate270(&image),
            _ => image,
        };
        Frame { at, w: image.width(), h: image.height(), pixels: image.into_raw() }
    }
}

#[cfg(windows)]
mod os {
    use super::Frame;
    use std::path::Path;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, PCWSTR, s, w};

    const PICTURE: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    pub struct Reel {
        reader: IMFSourceReader,
        size: (u32, u32),
        /// 一行多少字节，倒着存的（最下面一行在前）是负的
        row: i32,
        pub long: f64,
        pub sound: bool,
        /// 跳到的地方：先从前面的关键画面起，没到的不要
        from: f64,
        /// 头一张记的是第几秒：它不理会片子里写的从哪算起，全都晚这么多（没解过是 None）
        late: Option<f64>,
    }

    /// Windows 的 N 版、没装桌面体验的服务器版没有媒体基础：用到时才去找，没有就是没有（直接链接的话整个程序都起不来）
    fn entry(lib: PCWSTR, name: PCSTR) -> Result<unsafe extern "system" fn() -> isize, String> {
        // SAFETY: 系统目录里的库；名字和类型照 mfapi.h、mfreadwrite.h
        unsafe { LoadLibraryW(lib).ok().and_then(|lib| GetProcAddress(lib, name)) }.ok_or("这台 Windows 没装媒体功能包".into())
    }

    type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
    type Attributes = unsafe extern "system" fn(*mut *mut core::ffi::c_void, u32) -> HRESULT;
    type Kind = unsafe extern "system" fn(*mut *mut core::ffi::c_void) -> HRESULT;
    type Stream = unsafe extern "system" fn(MF_FILE_ACCESSMODE, MF_FILE_OPENMODE, MF_FILE_FLAGS, PCWSTR, *mut *mut core::ffi::c_void) -> HRESULT;
    type Open = unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT;

    fn why(e: windows::core::Error) -> String {
        format!("放不了：{}", e.message())
    }

    impl Reel {
        pub fn open(path: &Path, most: (u32, u32), one: bool) -> Result<Reel, String> {
            let (plat, read) = (w!("mfplat.dll"), w!("mfreadwrite.dll"));
            // SAFETY: 几个函数的类型见上；拿到的接口各归各，丢掉就放
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let startup: Startup = std::mem::transmute(entry(plat, s!("MFStartup"))?);
                let attributes: Attributes = std::mem::transmute(entry(plat, s!("MFCreateAttributes"))?);
                let kind: Kind = std::mem::transmute(entry(plat, s!("MFCreateMediaType"))?);
                let stream: Stream = std::mem::transmute(entry(plat, s!("MFCreateFile"))?);
                let open: Open = std::mem::transmute(entry(read, s!("MFCreateSourceReaderFromByteStream"))?);
                // 开了就开着：退出时系统收
                startup(MF_VERSION, MFSTARTUP_FULL).ok().map_err(why)?;
                let mut raw = std::ptr::null_mut();
                attributes(&mut raw, 2).ok().map_err(why)?;
                let how = IMFAttributes::from_raw(raw);
                // 换颜色、缩小都让它做
                how.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1).map_err(why)?;
                // 只要第一张的：不等后面的，解出来就给
                how.SetUINT32(&MF_LOW_LATENCY, one as u32).map_err(why)?;
                let url = HSTRING::from(path.as_os_str());
                let mut raw = std::ptr::null_mut();
                // 边取边放的还在往里写：允许别人写着
                stream(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_ALLOW_WRITE_SHARING, PCWSTR(url.as_ptr()), &mut raw).ok().map_err(why)?;
                let bytes = IMFByteStream::from_raw(raw);
                let mut raw = std::ptr::null_mut();
                open(bytes.as_raw(), how.as_raw(), &mut raw).ok().map_err(why)?;
                let reader = IMFSourceReader::from_raw(raw);
                reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(why)?;
                reader.SetStreamSelection(PICTURE, true).map_err(|_| "这个文件里没有画面".to_string())?;
                let own = reader.GetNativeMediaType(PICTURE, 0).and_then(|t| t.GetUINT64(&MF_MT_FRAME_SIZE)).map_err(why)?;
                let size = super::within((own >> 32) as f64, (own as u32) as f64, most);
                let mut raw = std::ptr::null_mut();
                kind(&mut raw).ok().map_err(why)?;
                let want = IMFMediaType::from_raw(raw);
                want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).map_err(why)?;
                want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).map_err(why)?;
                want.SetUINT64(&MF_MT_FRAME_SIZE, (size.0 as u64) << 32 | size.1 as u64).map_err(why)?;
                reader.SetCurrentMediaType(PICTURE, None, &want).map_err(why)?;
                let row = reader.GetCurrentMediaType(PICTURE).and_then(|t| t.GetUINT32(&MF_MT_DEFAULT_STRIDE)).map_or(size.0 as i32 * 4, |row| row as i32);
                let long = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0);
                let sound = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0).is_ok();
                Ok(Reel { reader, size, row, long: long as f64 / 1e7, sound, from: 0.0, late: None })
            }
        }

        pub fn seek(&mut self, at: f64) -> Result<(), String> {
            self.from = at;
            // 比片长还往后的它不让跳
            let at = (at + *self.late.get_or_insert(0.0)).min((self.long - 0.05).max(0.0));
            // SAFETY: 时间写成 100 纳秒一格的整数（GUID 全 0 就是这种）
            unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((at * 1e7) as i64)).map_err(why) }
        }

        pub fn next(&mut self) -> Option<Frame> {
            loop {
                let (mut flags, mut at, mut sample) = (0u32, 0i64, None);
                // SAFETY: 三个都是出参
                unsafe { self.reader.ReadSample(PICTURE, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample)).ok()? };
                let at = at as f64 / 1e7;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return None;
                }
                // 只来了个通知的
                let Some(sample) = sample else { continue };
                // 晚得多的是真的后来才有画面
                let at = at - *self.late.get_or_insert(if at < 0.5 { at } else { 0.0 });
                if at + 0.01 < self.from {
                    continue;
                }
                let pixels = self.pixels(&sample)?;
                return Some(Frame { at, w: self.size.0, h: self.size.1, pixels });
            }
        }

        fn pixels(&self, sample: &IMFSample) -> Option<Vec<u8>> {
            let ((w, h), row) = (self.size, self.row.unsigned_abs() as usize);
            // SAFETY: 锁着的时候才读，读的不超过它说的长度
            unsafe {
                let buffer = sample.ConvertToContiguousBuffer().ok()?;
                let (mut data, mut long) = (std::ptr::null_mut(), 0u32);
                buffer.Lock(&mut data, None, Some(&mut long)).ok()?;
                let all = std::slice::from_raw_parts(data, long as usize);
                let whole = all.len() >= row * h as usize && row >= w as usize * 4;
                let mut pixels = whole.then(|| super::rgba(all, row, w, h));
                let _ = buffer.Unlock();
                if let Some(pixels) = pixels.as_mut().filter(|_| self.row < 0) {
                    let line = w as usize * 4;
                    *pixels = pixels.chunks(line).rev().flatten().copied().collect();
                }
                pixels
            }
        }
    }
}

/// Linux 上没有一套系统自带的解码：装着 ffmpeg 就用它，它一张张写出来（PPM：头上写着多大）
#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    use super::Frame;
    use std::io::{BufReader, Read};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdout, Stdio};

    /// 每秒几张
    const RATE: f64 = 30.0;

    pub struct Reel {
        file: PathBuf,
        most: (u32, u32),
        pub long: f64,
        pub sound: bool,
        child: Child,
        out: BufReader<ChildStdout>,
        from: f64,
        n: u64,
    }

    impl Drop for Reel {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn start(file: &Path, (w, h): (u32, u32), from: f64) -> Result<(Child, BufReader<ChildStdout>), String> {
        let mut command = crate::net::command("ffmpeg");
        let fit = format!("scale=w='min({w},iw)':h='min({h},ih)':force_original_aspect_ratio=decrease,fps={RATE}");
        command.args(["-v", "error", "-nostdin", "-protocol_whitelist", "file", "-ss", &format!("{from:.3}"), "-i"]).arg(file).args(["-an", "-sn", "-vf", &fit, "-f", "image2pipe", "-c:v", "ppm", "-"]);
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = crate::net::spawn(&mut command).map_err(|_| "没有 ffmpeg：装上它就能在这里看视频".to_string())?;
        let out = BufReader::with_capacity(1 << 18, child.stdout.take().unwrap());
        Ok((child, out))
    }

    impl Reel {
        pub fn open(path: &Path, most: (u32, u32), _one: bool) -> Result<Reel, String> {
            let mut ask = crate::net::command("ffprobe");
            ask.args(["-v", "error", "-protocol_whitelist", "file", "-show_entries", "format=duration:stream=codec_type", "-of", "default=nw=1"]).arg(path);
            let told = crate::net::output(&mut ask).map_err(|_| "没有 ffmpeg：装上它就能在这里看视频".to_string())?;
            let told = String::from_utf8_lossy(&told.stdout).into_owned();
            let has = |line: &str| told.lines().any(|l| l == line);
            if !has("codec_type=video") {
                return Err("这个文件里没有画面".into());
            }
            let long = told.lines().find_map(|l| l.strip_prefix("duration=")?.parse().ok()).unwrap_or(0.0);
            let (child, out) = start(path, most, 0.0)?;
            Ok(Reel { file: path.to_path_buf(), most, long, sound: has("codec_type=audio"), child, out, from: 0.0, n: 0 })
        }

        pub fn seek(&mut self, at: f64) -> Result<(), String> {
            let (child, out) = start(&self.file, self.most, at)?;
            let mut old = std::mem::replace(&mut self.child, child);
            let _ = old.kill();
            let _ = old.wait();
            (self.out, self.from, self.n) = (out, at, 0);
            Ok(())
        }

        pub fn next(&mut self) -> Option<Frame> {
            let (w, h) = super::ppm(&mut self.out)?;
            let mut rgb = vec![0; w as usize * h as usize * 3];
            self.out.read_exact(&mut rgb).ok()?;
            let at = self.from + self.n as f64 / RATE;
            self.n += 1;
            Some(Frame { at, w, h, pixels: rgb.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect() })
        }
    }
}

/// PPM 的头：「P6 宽 高 255」，一项一行或者空格隔开
#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn ppm(from: &mut impl std::io::BufRead) -> Option<(u32, u32)> {
    let mut words = Vec::new();
    while words.len() < 4 {
        let mut word = Vec::new();
        loop {
            let mut one = [0];
            from.read_exact(&mut one).ok()?;
            if one[0].is_ascii_whitespace() {
                break;
            }
            word.push(one[0]);
        }
        if !word.is_empty() {
            words.push(String::from_utf8(word).ok()?);
        }
    }
    let size = |i: usize| words[i].parse::<u32>().ok().filter(|n| (1..=8192).contains(n));
    (words[0] == "P6" && words[3] == "255").then_some((size(1)?, size(2)?))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// 3 秒的小片子，一秒一个颜色：红、绿、蓝；有一条静音的声音
    pub const CLIP: &[u8] = include_bytes!("film-test.mp4");
    /// 一样的，没有声音
    pub const MUTE: &[u8] = include_bytes!("film-mute.mp4");

    /// 一分钟、每秒 15 张：红、绿、蓝一秒一换，有很小的声音；说有些什么的那段在最后
    pub const LONG: &[u8] = include_bytes!("film-long.mp4");

    /// 一样的一分钟，整张的画面只有第 0、10、35、50 秒四张
    pub const RARE: &[u8] = include_bytes!("film-rare.mp4");
    /// 同一个，装在 mkv 里
    pub const RARE_MKV: &[u8] = include_bytes!("film-rare.mkv");

    /// 每块画面、声音后面垫上 pad 字节没用的：放出来一样，码率高得多
    pub fn spread(from: &[u8], pad: usize) -> Vec<u8> {
        let find = |what: &[u8]| from.windows(4).enumerate().filter(|w| w.1 == what).map(|w| w.0).collect::<Vec<_>>();
        let num = |at: usize| u32::from_be_bytes(from[at..at + 4].try_into().unwrap()) as usize;
        let (data, about) = (find(b"mdat")[0] - 4, find(b"moov")[0] - 4);
        // stco：版本、几块、各在哪
        let spots: Vec<usize> = find(b"stco").into_iter().flat_map(|at| (0..num(at + 8)).map(move |i| at + 12 + i * 4)).collect();
        let mut starts: Vec<usize> = spots.iter().map(|s| num(*s)).collect();
        starts.sort();
        let (mut out, mut tail) = (from[..starts[0]].to_vec(), from[about..].to_vec());
        for (i, start) in starts.iter().enumerate() {
            let now = (out.len() as u32).to_be_bytes();
            spots.iter().filter(|s| num(**s) == *start).for_each(|s| tail[s - about..s - about + 4].copy_from_slice(&now));
            out.extend(&from[*start..starts.get(i + 1).copied().unwrap_or(about)]);
            out.resize(out.len() + pad, 0);
        }
        let long = ((out.len() - data) as u32).to_be_bytes();
        out[data..data + 4].copy_from_slice(&long);
        out.extend(tail);
        out
    }

    pub fn clip(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("edith-film-{}-{name}", crate::proto::new_id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    pub fn color(f: &Frame) -> char {
        assert_eq!(f.pixels.len(), (f.w * f.h * 4) as usize);
        let at = ((f.h / 2 * f.w + f.w / 2) * 4) as usize;
        let [r, g, b] = [f.pixels[at], f.pixels[at + 1], f.pixels[at + 2]];
        if r > g && r > b { '红' } else if g > b { '绿' } else { '蓝' }
    }

    /// 真的解一遍：时间往前走、颜色对、大的缩小、能跳；不是视频的说开不了
    #[test]
    fn reads_the_pictures() {
        let path = clip("片.mp4", CLIP);
        let mut reel = match Reel::open(&path, (80, 80)) {
            Err(why) if cfg!(target_os = "linux") => return eprintln!("没试：{why}"),
            reel => reel.unwrap(),
        };
        assert!((reel.long - 3.0).abs() < 0.2, "{}", reel.long);
        let mut all: Vec<(f64, char)> = Vec::new();
        while let Some(f) = reel.next() {
            assert_eq!((f.w, f.h), (80, 60));
            all.push((f.at, color(&f)));
        }
        assert!(all.len() >= 28 && all[0].0 < 0.05 && all.windows(2).all(|w| w[0].0 < w[1].0), "{all:?}");
        for (at, color) in [(0.5, '红'), (1.5, '绿'), (2.5, '蓝')] {
            assert_eq!(all.iter().rev().find(|f| f.0 <= at).unwrap().1, color, "{at}：{all:?}");
        }
        for (at, want) in [(2.45, '蓝'), (0.0, '红'), (2.85, '蓝'), (1.45, '绿')] {
            reel.seek(at).unwrap();
            let f = reel.next().unwrap();
            assert!((f.at - at).abs() < 0.12 && color(&f) == want, "{at}：{} {}", f.at, color(&f));
        }
        assert_eq!(poster(&path, (1000, 1000)).map(|f| (f.w, f.h, color(&f))), Some((160, 120, '红')));
        let whole = std::fs::read(&path).unwrap();
        assert_eq!(of_ends("a/片.mp4", whole.len(), &whole, (1000, 1000)).map(|f| (f.w, color(&f))), Some((160, '红')));
        drop(reel);
        // 后面还有好几兆：头、尾各归各位
        let mut long = whole;
        long.extend((3u32 << 20).to_be_bytes());
        long.extend(b"free");
        long.resize(long.len() + (3 << 20) - 8, 0);
        let two = [&long[..END], &long[long.len() - END..]].concat();
        assert_eq!(of_ends("片.mp4", long.len(), &two, (1000, 1000)).map(|f| color(&f)), Some('红'));
        std::fs::write(&path, "不是视频").unwrap();
        assert!(Reel::open(&path, (80, 80)).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fits_and_reads_heads() {
        assert_eq!([(1920.0, 1080.0), (100.0, 50.0), (1080.0, 1920.0), (3.0, 1.0)].map(|(w, h)| within(w, h, (600, 340))), [(600, 338), (100, 50), (192, 340), (4, 2)]);
        let head = |s: &str| ppm(&mut s.as_bytes());
        assert_eq!([head("P6\n80 60\n255\n…"), head("P5\n80 60\n255\n"), head("P6\n80 99999\n255\n"), head("P6\n80")], [Some((80, 60)), None, None, None]);
    }
}
