// RustCord: cameras only DirectShow offers, beside the Media Foundation ones.
//! Virtual cameras such as OBS's register as DirectShow capture filters, which Media
//! Foundation neither lists nor opens. These are read through a small filter graph
//! (camera, Windows' Sample Grabber, Null Renderer) and converted to top-down BGRA here.
// FFI: the DirectShow calls are unsafe, each block states what it relies on.
#![allow(unsafe_code)]
// The COM interfaces declared below keep their Windows names.
#![allow(non_snake_case)]

use super::{
    RawFrame,
    camera::{Device, NOT_FOUND, OPEN_FAILED, Outputs},
    camera_id,
};
use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError},
    },
};
use windows::{
    Win32::{
        Graphics::Gdi::BITMAPINFOHEADER,
        Media::{DirectShow::*, MediaFoundation::*},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IMoniker,
                StructuredStorage::IPropertyBag,
            },
            Variant::{VARIANT, VariantClear, VariantToStringAlloc},
        },
    },
    core::{
        BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, implement, interface, w,
    },
};

// Windows' Sample Grabber and Null Renderer (qedit.dll). Their header left the SDK, the
// filters still ship with Windows; these are the documented identifiers.
const CLSID_SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const CLSID_NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
/// `ISampleGrabber::SetCallback`: call `BufferCB` with the picture's bytes.
const BUFFER_CALLBACK: i32 = 1;

#[interface("0579154a-2b53-4994-b0d0-e773148eff85")]
unsafe trait ISampleGrabberCB: IUnknown {
    fn SampleCB(&self, time: f64, sample: *mut c_void) -> HRESULT;
    fn BufferCB(&self, time: f64, buffer: *mut u8, length: i32) -> HRESULT;
}

#[interface("6b652fff-11fe-4fce-92ad-0266b5d7c78f")]
unsafe trait ISampleGrabber: IUnknown {
    fn SetOneShot(&self, one_shot: BOOL) -> HRESULT;
    fn SetMediaType(&self, kind: *const AM_MEDIA_TYPE) -> HRESULT;
    fn GetConnectedMediaType(&self, kind: *mut AM_MEDIA_TYPE) -> HRESULT;
    fn SetBufferSamples(&self, buffer: BOOL) -> HRESULT;
    fn GetCurrentBuffer(&self, size: *mut i32, buffer: *mut i32) -> HRESULT;
    fn GetCurrentSample(&self, sample: *mut *mut c_void) -> HRESULT;
    fn SetCallback(&self, callback: *mut c_void, which: i32) -> HRESULT;
}

/// A DirectShow capture filter, with what identifies it.
struct Entry {
    moniker: IMoniker,
    device: Device,
    /// The device's system path, lowercase; virtual cameras have none.
    path: Option<String>,
}

/// # Safety
/// COM must be initialized on this thread.
unsafe fn property(bag: &IPropertyBag, name: PCWSTR) -> Option<String> {
    // SAFETY: The VARIANT is cleared and the string freed below.
    unsafe {
        let mut value = VARIANT::default();
        bag.Read(name, &mut value, None).ok()?;
        let text = VariantToStringAlloc(&value).ok().and_then(|text| {
            let string = text.to_string().ok();
            CoTaskMemFree(Some(text.0.cast()));
            string
        });
        let _ = VariantClear(&mut value);
        text.filter(|text| !text.is_empty())
    }
}

/// # Safety
/// COM must be initialized on this thread.
unsafe fn entries() -> Vec<Entry> {
    // SAFETY: Plain DirectShow device enumeration on objects created here.
    unsafe {
        let Ok(devices) = CoCreateInstance::<_, ICreateDevEnum>(
            &CLSID_SystemDeviceEnum,
            None,
            CLSCTX_INPROC_SERVER,
        ) else {
            return Vec::new();
        };
        let mut list = None;
        // (S_FALSE and no list: the category is empty.)
        if devices
            .CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut list, 0)
            .is_err()
        {
            return Vec::new();
        }
        let Some(list) = list else { return Vec::new() };
        let mut out = Vec::new();
        while out.len() < 64 {
            let mut slot = [None];
            if list.Next(&mut slot, None) != windows::Win32::Foundation::S_OK {
                break;
            }
            let Some(moniker) = slot[0].take() else { break };
            let Ok(bag) = moniker.BindToStorage::<_, _, IPropertyBag>(None, None) else {
                continue;
            };
            let name = property(&bag, w!("FriendlyName")).unwrap_or_else(|| "Camera".into());
            let path = property(&bag, w!("DevicePath")).map(|path| path.to_lowercase());
            let key = match &path {
                Some(path) => path.clone(),
                None => format!("{}|{name}", property(&bag, w!("CLSID")).unwrap_or_default()),
            };
            out.push(Entry {
                moniker,
                device: Device {
                    id: camera_id(&format!("dshow:{key}")),
                    name,
                },
                path,
            });
        }
        out
    }
}

/// Cameras only DirectShow lists: those whose system path is not among `known` (Media
/// Foundation's symbolic links, lowercase).
///
/// # Safety
/// COM must be initialized on this thread.
pub(crate) unsafe fn devices(known: &[String]) -> Vec<Device> {
    let known: Vec<&str> = known.iter().map(|link| device_of(link)).collect();
    // SAFETY: Forwarded.
    unsafe { entries() }
        .into_iter()
        .filter(|entry| {
            entry
                .path
                .as_deref()
                .is_none_or(|path| !known.contains(&device_of(path)))
        })
        .map(|entry| entry.device)
        .collect()
}

/// A system path without its device-interface class: Media Foundation names a camera
/// by its camera interface, DirectShow by its video one, both on the same device.
fn device_of(path: &str) -> &str {
    path.rsplit_once("#{").map_or(path, |(device, _)| device)
}

/// A media type DirectShow allocated: freed with its format block when dropped.
struct MediaType(*mut AM_MEDIA_TYPE);
impl Drop for MediaType {
    fn drop(&mut self) {
        if self.0.is_null() {
            return;
        }
        // SAFETY: The type and its format block were allocated with CoTaskMemAlloc by the
        // filter that returned them, and are owned here.
        unsafe {
            free_format(&mut *self.0);
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}

/// Free what a media type points to (not the type itself).
///
/// # Safety
/// `kind` was filled in by DirectShow and is not used for its format afterwards.
unsafe fn free_format(kind: &mut AM_MEDIA_TYPE) {
    // SAFETY: See above.
    unsafe {
        if !kind.pbFormat.is_null() {
            CoTaskMemFree(Some(kind.pbFormat.cast()));
            kind.pbFormat = std::ptr::null_mut();
            kind.cbFormat = 0;
        }
        std::mem::ManuallyDrop::drop(&mut kind.pUnk);
        kind.pUnk = std::mem::ManuallyDrop::new(None);
    }
}

/// The pixel layouts converted here. Anything else is converted to RGB32 by whatever
/// decoder DirectShow finds (MJPEG, for one).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pixel {
    Bgra,
    Bgr,
    Nv12,
    I420,
    Yuy2,
}

impl Pixel {
    fn of(subtype: &GUID) -> Option<Self> {
        Some(match *subtype {
            MEDIASUBTYPE_RGB32 | MEDIASUBTYPE_ARGB32 => Self::Bgra,
            MEDIASUBTYPE_RGB24 => Self::Bgr,
            MEDIASUBTYPE_NV12 => Self::Nv12,
            MEDIASUBTYPE_I420 | MEDIASUBTYPE_IYUV => Self::I420,
            MEDIASUBTYPE_YUY2 => Self::Yuy2,
            _ => return None,
        })
    }
}

/// What a video media type says about its pictures.
struct Described {
    width: u32,
    height: u32,
    /// A positive height on an RGB type: the rows run bottom-up.
    bottom_up: bool,
    fps: f64,
}

/// # Safety
/// `kind.pbFormat` holds `kind.cbFormat` bytes.
unsafe fn describe(kind: &AM_MEDIA_TYPE) -> Option<Described> {
    if kind.majortype != MEDIATYPE_Video || kind.pbFormat.is_null() {
        return None;
    }
    let size = kind.cbFormat as usize;
    // SAFETY: Each read stays inside the format block (checked against its size); the
    // block need not be aligned.
    let (header, frame_time) = unsafe {
        if kind.formattype == FORMAT_VideoInfo && size >= size_of::<VIDEOINFOHEADER>() {
            let info = kind.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned();
            (info.bmiHeader, info.AvgTimePerFrame)
        } else if kind.formattype == FORMAT_VideoInfo2 && size >= size_of::<VIDEOINFOHEADER2>() {
            let info = kind.pbFormat.cast::<VIDEOINFOHEADER2>().read_unaligned();
            (info.bmiHeader, info.AvgTimePerFrame)
        } else {
            return None;
        }
    };
    let BITMAPINFOHEADER {
        biWidth, biHeight, ..
    } = header;
    let (width, height) = (biWidth.unsigned_abs(), biHeight.unsigned_abs());
    let rgb = matches!(Pixel::of(&kind.subtype), Some(Pixel::Bgra | Pixel::Bgr));
    (width >= 2 && height >= 2 && width <= 3840 && height <= 2160).then_some(Described {
        width,
        height,
        bottom_up: rgb && biHeight > 0,
        // (In 100 ns units; a camera that does not say runs at 30.)
        fps: if frame_time > 0 {
            10_000_000.0 / frame_time as f64
        } else {
            30.0
        },
    })
}

/// An open, connected filter graph, stopped when dropped (which frees the camera).
struct Graph {
    control: IMediaControl,
    events: IMediaEvent,
    grabber: ISampleGrabber,
    width: u32,
    height: u32,
    pixel: Pixel,
    bottom_up: bool,
    // (Released last: the filters live in it.)
    _graph: IGraphBuilder,
}
impl Drop for Graph {
    fn drop(&mut self) {
        // SAFETY: Live objects; stopping waits for the streaming thread, after which the
        // callback is not called again and is released.
        unsafe {
            let _ = self.control.Stop();
            let _ = self
                .grabber
                .SetCallback(std::ptr::null_mut(), BUFFER_CALLBACK);
        }
    }
}

/// Pick the camera format closest to `want` and `want_fps` (as camera_windows.rs does for
/// Media Foundation: the largest not above it, 24 pictures a second or more, preferring ones
/// converted here) and set it. Returns the chosen subtype.
///
/// # Safety
/// COM must be initialized on this thread.
unsafe fn choose_format(
    config: &IAMStreamConfig,
    want: (u32, u32),
    want_fps: u32,
) -> Option<GUID> {
    // SAFETY: Every media type returned is owned by a MediaType and freed.
    unsafe {
        let (mut count, mut size) = (0i32, 0i32);
        config.GetNumberOfCapabilities(&mut count, &mut size).ok()?;
        let mut caps = vec![0u8; size.clamp(128, 4096) as usize];
        let mut best: Option<(MediaType, _)> = None;
        for index in 0..count.min(256) {
            let mut kind = std::ptr::null_mut();
            if config
                .GetStreamCaps(index, &mut kind, caps.as_mut_ptr())
                .is_err()
            {
                continue;
            }
            let kind = MediaType(kind);
            if kind.0.is_null() {
                continue;
            }
            let Some(info) = describe(&*kind.0) else {
                continue;
            };
            let score = super::camera::format_rank(
                info.width,
                info.height,
                info.fps,
                want,
                want_fps,
                Pixel::of(&(*kind.0).subtype).is_some(),
            );
            if best.as_ref().is_none_or(|(_, top)| score > *top) {
                best = Some((kind, score));
            }
        }
        let (kind, _) = best?;
        if let Err(error) = config.SetFormat(kind.0) {
            log::warn!(
                "voice camera: DirectShow format not taken ({error}); using the camera's own"
            );
        }
        Some((*kind.0).subtype)
    }
}

/// Build the graph for camera `id`, connected but not running.
///
/// # Safety
/// COM must be initialized on this thread.
unsafe fn build(id: u64, want: (u32, u32), want_fps: u32) -> Result<Graph, &'static str> {
    // SAFETY: DirectShow calls on objects created here.
    unsafe {
        let entry = entries()
            .into_iter()
            .find(|entry| entry.device.id == id)
            .ok_or(NOT_FOUND)?;
        let camera: IBaseFilter = entry
            .moniker
            .BindToObject(None, None)
            .map_err(|_| OPEN_FAILED)?;
        let graph: IGraphBuilder = CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER)
            .map_err(|_| OPEN_FAILED)?;
        let builder: ICaptureGraphBuilder2 =
            CoCreateInstance(&CLSID_CaptureGraphBuilder2, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| OPEN_FAILED)?;
        builder.SetFiltergraph(&graph).map_err(|_| OPEN_FAILED)?;
        graph
            .AddFilter(&camera, w!("Camera"))
            .map_err(|_| OPEN_FAILED)?;

        // Some virtual cameras do not name their pin's category: then any video pin.
        let categories = [Some(&PIN_CATEGORY_CAPTURE as *const GUID), None];
        let mut subtype = None;
        for category in categories {
            let mut config: *mut c_void = std::ptr::null_mut();
            if builder
                .FindInterface(
                    category,
                    Some(&MEDIATYPE_Video),
                    &camera,
                    &IAMStreamConfig::IID,
                    &mut config,
                )
                .is_ok()
                && !config.is_null()
            {
                let config = IAMStreamConfig::from_raw(config);
                subtype = choose_format(&config, want, want_fps);
                break;
            }
        }

        let grabber_filter: IBaseFilter =
            CoCreateInstance(&CLSID_SAMPLE_GRABBER, None, CLSCTX_INPROC_SERVER).map_err(|_| {
                log::warn!("voice camera: Windows' DirectShow Sample Grabber is missing");
                OPEN_FAILED
            })?;
        let grabber: ISampleGrabber = grabber_filter.cast().map_err(|_| OPEN_FAILED)?;
        let renderer: IBaseFilter =
            CoCreateInstance(&CLSID_NULL_RENDERER, None, CLSCTX_INPROC_SERVER)
                .map_err(|_| OPEN_FAILED)?;
        // A layout converted here passes through untouched; anything else becomes RGB32.
        let accept = AM_MEDIA_TYPE {
            majortype: MEDIATYPE_Video,
            subtype: subtype
                .filter(|kind| Pixel::of(kind).is_some())
                .unwrap_or(MEDIASUBTYPE_RGB32),
            ..Default::default()
        };
        grabber
            .SetMediaType(&accept)
            .ok()
            .map_err(|_| OPEN_FAILED)?;
        grabber
            .SetBufferSamples(false.into())
            .ok()
            .map_err(|_| OPEN_FAILED)?;
        grabber
            .SetOneShot(false.into())
            .ok()
            .map_err(|_| OPEN_FAILED)?;
        graph
            .AddFilter(&grabber_filter, w!("Grabber"))
            .map_err(|_| OPEN_FAILED)?;
        graph
            .AddFilter(&renderer, w!("Renderer"))
            .map_err(|_| OPEN_FAILED)?;
        let connected = categories.into_iter().any(|category| {
            builder
                .RenderStream(
                    category,
                    &MEDIATYPE_Video,
                    &camera,
                    &grabber_filter,
                    &renderer,
                )
                .is_ok()
        });
        if !connected {
            log::warn!("voice camera: the DirectShow camera could not be connected");
            return Err(OPEN_FAILED);
        }
        // Pictures as fast as they come: no clock to drop "late" ones against.
        if let Ok(filter) = graph.cast::<IMediaFilter>() {
            let _ = filter.SetSyncSource(None);
        }

        let mut kind = AM_MEDIA_TYPE::default();
        grabber
            .GetConnectedMediaType(&mut kind)
            .ok()
            .map_err(|_| OPEN_FAILED)?;
        let described = describe(&kind);
        let pixel = Pixel::of(&kind.subtype);
        free_format(&mut kind);
        let (Some(info), Some(pixel)) = (described, pixel) else {
            log::warn!("voice camera: the DirectShow camera connected with an unusable format");
            return Err(OPEN_FAILED);
        };
        log::info!(
            "voice camera: DirectShow \"{}\" at {}x{} {pixel:?}",
            entry.device.name,
            info.width,
            info.height
        );
        Ok(Graph {
            control: graph.cast().map_err(|_| OPEN_FAILED)?,
            events: graph.cast().map_err(|_| OPEN_FAILED)?,
            grabber,
            width: info.width,
            height: info.height,
            pixel,
            bottom_up: info.bottom_up,
            _graph: graph,
        })
    }
}

/// The size camera `id` delivers when asked for `want` and `want_fps` (connects it
/// briefly).
///
/// # Safety
/// COM must be initialized on this thread.
pub(crate) unsafe fn size(
    id: u64,
    want: (u32, u32),
    want_fps: u32,
) -> Result<(u32, u32), &'static str> {
    // SAFETY: Forwarded.
    let graph = unsafe { build(id, want, want_fps) }?;
    Ok((graph.width, graph.height))
}

/// Where the camera's pictures go, used from DirectShow's streaming thread.
struct Sink {
    frames: SyncSender<RawFrame>,
    recycle: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    width: usize,
    height: usize,
    pixel: Pixel,
    bottom_up: bool,
}

#[implement(ISampleGrabberCB)]
struct Grabber(Mutex<Sink>);

impl ISampleGrabberCB_Impl for Grabber_Impl {
    unsafe fn SampleCB(&self, _time: f64, _sample: *mut c_void) -> HRESULT {
        HRESULT(0)
    }

    unsafe fn BufferCB(&self, _time: f64, buffer: *mut u8, length: i32) -> HRESULT {
        let Ok(sink) = self.0.lock() else {
            return HRESULT(0);
        };
        if buffer.is_null() || length <= 0 || sink.pending.swap(true, Ordering::AcqRel) {
            return HRESULT(0);
        }
        // SAFETY: DirectShow hands over `length` readable bytes for the call.
        let picture = unsafe { std::slice::from_raw_parts(buffer, length as usize) };
        let mut data = sink.recycle.try_recv().unwrap_or_default();
        if !to_bgra(
            sink.pixel,
            sink.bottom_up,
            sink.width,
            sink.height,
            picture,
            &mut data,
        ) {
            // The camera switched to another format mid-stream (as camera_windows.rs).
            log::warn!("voice camera: the camera changed its format; stopping");
            sink.stop.store(true, Ordering::Release);
            return HRESULT(0);
        }
        let frame = RawFrame {
            width: sink.width as u32,
            height: sink.height as u32,
            stride: sink.width * 4,
            data,
        };
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) =
            sink.frames.try_send(frame)
        {
            sink.pending.store(false, Ordering::Release);
        }
        HRESULT(0)
    }
}

/// Open camera `id`, report the outcome on `opened`, then deliver pictures until `halt`,
/// the worker's cancellation or a failure.
///
/// # Safety
/// COM must be initialized on this thread.
pub(crate) unsafe fn run(
    id: u64,
    want: (u32, u32),
    want_fps: u32,
    outputs: Outputs,
    halt: &AtomicBool,
    opened: SyncSender<Result<(), &'static str>>,
) {
    let Outputs {
        frames,
        recycle,
        stop,
        pending,
        cancel,
    } = outputs;
    // SAFETY: DirectShow calls on the graph built here, on this thread.
    unsafe {
        let graph = match build(id, want, want_fps) {
            Ok(graph) => graph,
            Err(error) => {
                let _ = opened.send(Err(error));
                return;
            }
        };
        let callback: ISampleGrabberCB = Grabber(Mutex::new(Sink {
            frames,
            recycle,
            stop: stop.clone(),
            pending,
            width: graph.width as usize,
            height: graph.height as usize,
            pixel: graph.pixel,
            bottom_up: graph.bottom_up,
        }))
        .into();
        let started = graph
            .grabber
            .SetCallback(callback.as_raw(), BUFFER_CALLBACK)
            .ok()
            .is_ok()
            && graph.control.Run().is_ok();
        let _ = opened.send(if started { Ok(()) } else { Err(OPEN_FAILED) });
        if !started {
            return;
        }
        while !halt.load(Ordering::Acquire)
            && !cancel.load(Ordering::Acquire)
            && !stop.load(Ordering::Acquire)
        {
            let (mut code, mut first, mut second) = (0i32, 0isize, 0isize);
            // (Waits up to 100 ms: this loop's pace.)
            if graph
                .events
                .GetEvent(&mut code, &mut first, &mut second, 100)
                .is_err()
            {
                continue;
            }
            let _ = graph.events.FreeEventParams(code, first, second);
            if matches!(
                code as u32,
                EC_DEVICE_LOST
                    | EC_ERRORABORT
                    | EC_ERRORABORTEX
                    | EC_COMPLETE
                    | EC_ERROR_STILLPLAYING
            ) {
                log::warn!("voice camera: the DirectShow camera stopped (event {code})");
                stop.store(true, Ordering::Release);
            }
        }
        drop(graph);
    }
}

/// Convert one picture into `data` as top-down, opaque BGRA rows of `width * 4` bytes.
/// False if `picture` is too short for the format (the camera changed it).
fn to_bgra(
    pixel: Pixel,
    bottom_up: bool,
    width: usize,
    height: usize,
    picture: &[u8],
    data: &mut Vec<u8>,
) -> bool {
    let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
    let stride = match pixel {
        // (DIB rows are padded to 4 bytes.)
        Pixel::Bgra => width * 4,
        Pixel::Bgr => (width * 3).next_multiple_of(4),
        Pixel::Yuy2 => chroma_width * 4,
        Pixel::Nv12 | Pixel::I420 => width,
    };
    let needed = match pixel {
        Pixel::Nv12 | Pixel::I420 => width * height + 2 * chroma_width * chroma_height,
        _ => stride * height,
    };
    if picture.len() < needed {
        return false;
    }
    let row_bytes = width * 4;
    data.resize(row_bytes * height, 0);
    let bgra = |[r, g, b]: [u8; 3]| [b, g, r, 255];
    for (y, line) in data.chunks_exact_mut(row_bytes).enumerate() {
        let (pixels, _) = line.as_chunks_mut::<4>();
        let source_row = if bottom_up { height - 1 - y } else { y };
        let row = &picture[source_row * stride..];
        match pixel {
            Pixel::Bgra => {
                for (out, input) in pixels.iter_mut().zip(row.as_chunks::<4>().0) {
                    *out = [input[0], input[1], input[2], 255];
                }
            }
            Pixel::Bgr => {
                for (out, input) in pixels.iter_mut().zip(row.as_chunks::<3>().0) {
                    *out = [input[0], input[1], input[2], 255];
                }
            }
            Pixel::Yuy2 => {
                for (x, out) in pixels.iter_mut().enumerate() {
                    let pair = &row[(x / 2) * 4..];
                    let luma = if x % 2 == 0 { pair[0] } else { pair[2] };
                    *out = bgra(crate::video_rgba::rgb(luma, pair[1], pair[3]));
                }
            }
            Pixel::Nv12 => {
                let chroma = &picture[width * height + (y / 2) * chroma_width * 2..];
                for (x, out) in pixels.iter_mut().enumerate() {
                    let uv = (x / 2) * 2;
                    *out = bgra(crate::video_rgba::rgb(row[x], chroma[uv], chroma[uv + 1]));
                }
            }
            Pixel::I420 => {
                let plane = chroma_width * chroma_height;
                let u = &picture[width * height + (y / 2) * chroma_width..];
                let v = &picture[width * height + plane + (y / 2) * chroma_width..];
                for (x, out) in pixels.iter_mut().enumerate() {
                    *out = bgra(crate::video_rgba::rgb(row[x], u[x / 2], v[x / 2]));
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_matches_across_its_interface_classes() {
        let media_foundation = r"\?\usb#vid_3188&pid_1000&mi_00#8&792477d&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global";
        let direct_show = r"\?\usb#vid_3188&pid_1000&mi_00#8&792477d&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        assert_eq!(device_of(media_foundation), device_of(direct_show));
    }

    #[test]
    fn bottom_up_rgb24_rows_are_flipped_and_padded() {
        // 2x2, rows padded from 6 to 8 bytes; the first row in memory is the bottom one.
        let picture = [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0];
        let mut data = Vec::new();
        assert!(to_bgra(Pixel::Bgr, true, 2, 2, &picture, &mut data));
        assert_eq!(
            data,
            [7, 8, 9, 255, 10, 11, 12, 255, 1, 2, 3, 255, 4, 5, 6, 255]
        );
    }

    #[test]
    fn nv12_grey_stays_grey_and_short_pictures_are_refused() {
        let (width, height) = (4, 2);
        let mut picture = vec![126u8; width * height];
        picture.extend([128u8; 4]);
        let mut data = Vec::new();
        assert!(to_bgra(
            Pixel::Nv12,
            false,
            width,
            height,
            &picture,
            &mut data
        ));
        assert!(
            data.as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2] && pixel[3] == 255)
        );
        assert!(!to_bgra(
            Pixel::Nv12,
            false,
            width,
            height,
            &picture[..10],
            &mut data
        ));
    }

    #[test]
    fn yuy2_and_i420_match_nv12() {
        let (width, height) = (2, 2);
        let nv12 = [16, 235, 81, 145, 90, 240];
        let i420 = [16, 235, 81, 145, 90, 240];
        let yuy2 = [16, 90, 235, 240, 81, 90, 145, 240];
        let (mut a, mut b, mut c) = (Vec::new(), Vec::new(), Vec::new());
        assert!(to_bgra(Pixel::Nv12, false, width, height, &nv12, &mut a));
        assert!(to_bgra(Pixel::I420, false, width, height, &i420, &mut b));
        assert!(to_bgra(Pixel::Yuy2, false, width, height, &yuy2, &mut c));
        assert_eq!(a, b);
        assert_eq!(a, c);
    }
}
