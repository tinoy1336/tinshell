//! GStreamer `playbin3` backend over the system libgstreamer. GStreamer
//! initializes on the first play request, never at process start; each load
//! builds a fresh pipeline because reuse keeps stale duration after auto-advance.

use crate::pipeline::{PlaybackBackend, UnavailableBackend};

/// Default caps for the video appsink: straight RGBA pixels.
pub const DEFAULT_VIDEO_CAPS: &str = "video/x-raw,format=RGBA";
/// Playbin flag: render the video stream.
pub const PLAY_FLAG_VIDEO: u32 = 1 << 0;
/// Playbin flag: render the audio stream.
pub const PLAY_FLAG_AUDIO: u32 = 1 << 1;
/// Playbin flag: render subtitles.
pub const PLAY_FLAG_TEXT: u32 = 1 << 2;
/// Playbin flag: software volume.
pub const PLAY_FLAG_SOFT_VOLUME: u32 = 1 << 4;
/// Playbin flag: buffer demuxed data.
pub const PLAY_FLAG_BUFFERING: u32 = 1 << 8;
/// Playbin flag: deinterlace video.
pub const PLAY_FLAG_DEINTERLACE: u32 = 1 << 9;
/// Playbin flag: software colour balance.
pub const PLAY_FLAG_SOFT_COLORBALANCE: u32 = 1 << 10;
/// Default playbin flags, matching GStreamer's own default.
pub const DEFAULT_PLAY_FLAGS: u32 = 0x0717;

/// Playbin feature flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayFlags(u32);

impl PlayFlags {
    pub const DEFAULT: Self = Self(DEFAULT_PLAY_FLAGS);

    pub const fn new(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn audio(self) -> bool {
        self.0 & PLAY_FLAG_AUDIO != 0
    }

    pub const fn video(self) -> bool {
        self.0 & PLAY_FLAG_VIDEO != 0
    }

    pub const fn text(self) -> bool {
        self.0 & PLAY_FLAG_TEXT != 0
    }

    pub const fn set(self, flag: u32, enabled: bool) -> Self {
        if enabled {
            Self(self.0 | flag)
        } else {
            Self(self.0 & !flag)
        }
    }

    pub const fn for_options(audio: bool, video: bool, text: bool) -> Self {
        Self::DEFAULT
            .set(PLAY_FLAG_AUDIO, audio)
            .set(PLAY_FLAG_VIDEO, video)
            .set(PLAY_FLAG_TEXT, text)
    }
}

impl Default for PlayFlags {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Sink choice for decoded video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoSinkConfig {
    /// Build no video sink. The video flag should also be cleared.
    Disabled,
    /// A headless appsink that delivers RGBA frames through [`Frame`].
    Appsink,
    /// A named GStreamer element factory, such as `fakesink`.
    Element(String),
}

/// Sink choice for audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSinkConfig {
    /// GStreamer's auto-selected output sink.
    Default,
    /// A named GStreamer element factory, such as `fakesink`.
    Element(String),
}

/// Options for one backend instance. Defaults play audio and video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GStreamerOptions {
    pub audio: bool,
    pub video: bool,
    pub text: bool,
    pub video_sink: VideoSinkConfig,
    pub audio_sink: AudioSinkConfig,
    pub video_caps: String,
    pub sync: bool,
}

impl Default for GStreamerOptions {
    fn default() -> Self {
        Self {
            audio: true,
            video: true,
            text: true,
            video_sink: VideoSinkConfig::Appsink,
            audio_sink: AudioSinkConfig::Default,
            video_caps: DEFAULT_VIDEO_CAPS.to_string(),
            sync: true,
        }
    }
}

impl GStreamerOptions {
    pub fn play_flags(&self) -> PlayFlags {
        PlayFlags::for_options(self.audio, self.video, self.text)
    }
}

/// Build a playbin3 backend, falling back only when GStreamer cannot initialize.
pub fn default_backend() -> Box<dyn PlaybackBackend> {
    match GStreamerBackend::new(GStreamerOptions::default()) {
        Ok(backend) => Box::new(backend),
        Err(_) => Box::new(UnavailableBackend),
    }
}

#[cfg(has_gstreamer)]
mod sys {
    #![allow(unsafe_code)]

    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
    use std::ptr::{self, NonNull};
    use std::sync::OnceLock;

    use super::{AudioSinkConfig, GStreamerOptions, VideoSinkConfig};
    use crate::pipeline::{
        BackendEvent, Frame, GST_DECODER_RANK, PIPELINE_FACTORY, PlaybackBackend, StreamTags,
    };

    const GST_STATE_NULL: c_int = 1;
    const GST_STATE_PAUSED: c_int = 3;
    const GST_STATE_PLAYING: c_int = 4;
    const GST_STATE_CHANGE_FAILURE: c_int = 0;
    const GST_FORMAT_TIME: c_int = 3;
    const GST_SEEK_FLAG_FLUSH: c_int = 1 << 0;
    const GST_SEEK_FLAG_ACCURATE: c_int = 1 << 1;
    const GST_SEEK_TYPE_SET: c_int = 1;
    const GST_SEEK_TYPE_NONE: c_int = 0;
    const GST_MAP_READ: c_int = 1;
    const GST_CLOCK_TIME_NONE: u64 = u64::MAX;

    const GST_MESSAGE_EOS: c_int = 1 << 0;
    const GST_MESSAGE_ERROR: c_int = 1 << 1;
    const GST_MESSAGE_TAG: c_int = 1 << 4;
    const GST_MESSAGE_STATE_CHANGED: c_int = 1 << 6;
    const GST_MESSAGE_ASYNC_DONE: c_int = 1 << 21;
    const MESSAGE_MASK: c_int = GST_MESSAGE_EOS
        | GST_MESSAGE_ERROR
        | GST_MESSAGE_TAG
        | GST_MESSAGE_STATE_CHANGED
        | GST_MESSAGE_ASYNC_DONE;

    #[repr(C)]
    struct GstElement {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstObject {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstBus {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstTagList {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstSample {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstBuffer {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstCaps {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstStructure {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstAppSink {
        _private: [u8; 0],
    }
    #[repr(C)]
    struct GstMiniObject {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct GError {
        domain: c_uint,
        code: c_int,
        message: *mut c_char,
    }

    // Prefix layout of GstMiniObject plus the GstMessage public fields.
    #[repr(C)]
    #[allow(dead_code)]
    struct GstMiniObjectHeader {
        g_type: usize,
        refcount: c_int,
        lockstate: c_int,
        flags: c_uint,
        copy: *const c_void,
        dispose: *const c_void,
        free: *const c_void,
        priv_uint: c_uint,
        priv_pointer: *mut c_void,
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct GstMessage {
        mini_object: GstMiniObjectHeader,
        message_type: c_int,
        timestamp: u64,
        src: *mut GstObject,
        seqnum: u32,
    }

    #[repr(C)]
    struct GstMapInfo {
        memory: *mut c_void,
        flags: c_int,
        data: *mut u8,
        size: usize,
        maxsize: usize,
        user_data: [*mut c_void; 4],
        reserved: [*mut c_void; 4],
    }

    impl Default for GstMapInfo {
        fn default() -> Self {
            Self {
                memory: ptr::null_mut(),
                flags: 0,
                data: ptr::null_mut(),
                size: 0,
                maxsize: 0,
                user_data: [ptr::null_mut(); 4],
                reserved: [ptr::null_mut(); 4],
            }
        }
    }

    // SAFETY: every declared symbol matches the libgstreamer/libgobject C ABI;
    // callers pass live non-null pointers and check returned handles.
    unsafe extern "C" {
        fn gst_init_check(
            argc: *mut c_int,
            argv: *mut *mut *mut c_char,
            error: *mut *mut GError,
        ) -> c_int;
        fn gst_element_factory_make(factory: *const c_char, name: *const c_char)
        -> *mut GstElement;
        fn gst_registry_get() -> *mut c_void;
        fn gst_registry_lookup_feature(registry: *mut c_void, name: *const c_char) -> *mut c_void;
        fn gst_plugin_feature_set_rank(feature: *mut c_void, rank: c_uint);
        #[cfg(test)]
        fn gst_plugin_feature_get_rank(feature: *mut c_void) -> c_uint;
        fn gst_element_set_state(element: *mut GstElement, state: c_int) -> c_int;
        fn gst_element_get_bus(element: *mut GstElement) -> *mut GstBus;
        fn gst_element_query_position(
            element: *mut GstElement,
            format: c_int,
            current: *mut i64,
        ) -> c_int;
        fn gst_element_query_duration(
            element: *mut GstElement,
            format: c_int,
            duration: *mut i64,
        ) -> c_int;
        fn gst_element_seek(
            element: *mut GstElement,
            rate: f64,
            format: c_int,
            flags: c_int,
            start_type: c_int,
            start: i64,
            stop_type: c_int,
            stop: i64,
        ) -> c_int;
        fn gst_bus_timed_pop_filtered(
            bus: *mut GstBus,
            timeout: u64,
            types: c_int,
        ) -> *mut GstMessage;
        fn gst_bus_set_flushing(bus: *mut GstBus, flushing: c_int);
        fn gst_message_parse_error(
            message: *mut GstMessage,
            error: *mut *mut GError,
            debug: *mut *mut c_char,
        );
        fn gst_message_parse_tag(message: *mut GstMessage, tag_list: *mut *mut GstTagList);
        fn gst_message_parse_state_changed(
            message: *mut GstMessage,
            old_state: *mut c_int,
            new_state: *mut c_int,
            pending: *mut c_int,
        );
        fn gst_tag_list_get_string(
            list: *const GstTagList,
            tag: *const c_char,
            value: *mut *mut c_char,
        ) -> c_int;
        fn gst_tag_list_get_sample(
            list: *const GstTagList,
            tag: *const c_char,
            sample: *mut *mut GstSample,
        ) -> c_int;
        fn gst_sample_get_buffer(sample: *mut GstSample) -> *mut GstBuffer;
        fn gst_sample_get_caps(sample: *mut GstSample) -> *mut GstCaps;
        fn gst_sample_unref(sample: *mut GstSample);
        fn gst_caps_from_string(text: *const c_char) -> *mut GstCaps;
        fn gst_caps_unref(caps: *mut GstCaps);
        fn gst_caps_get_structure(caps: *mut GstCaps, index: c_uint) -> *mut GstStructure;
        fn gst_structure_get_int(
            structure: *const GstStructure,
            field: *const c_char,
            value: *mut c_int,
        ) -> c_int;
        fn gst_structure_get_string(
            structure: *const GstStructure,
            field: *const c_char,
        ) -> *const c_char;
        fn gst_buffer_map(buffer: *mut GstBuffer, info: *mut GstMapInfo, flags: c_int) -> c_int;
        fn gst_buffer_unmap(buffer: *mut GstBuffer, info: *mut GstMapInfo);
        fn gst_app_sink_set_caps(sink: *mut GstAppSink, caps: *const GstCaps);
        fn gst_app_sink_set_max_buffers(sink: *mut GstAppSink, max_buffers: c_uint);
        fn gst_app_sink_set_drop(sink: *mut GstAppSink, drop: c_int);
        fn gst_app_sink_set_emit_signals(sink: *mut GstAppSink, emit: c_int);
        fn gst_app_sink_try_pull_sample(sink: *mut GstAppSink, timeout: u64) -> *mut GstSample;
        fn gst_app_sink_try_pull_preroll(sink: *mut GstAppSink, timeout: u64) -> *mut GstSample;
        fn g_object_set(object: *mut c_void, first_property_name: *const c_char, ...);
        #[cfg(test)]
        fn g_object_get(object: *mut c_void, first_property_name: *const c_char, ...);
        fn gst_object_unref(object: *mut GstObject);
        fn gst_mini_object_unref(object: *mut GstMiniObject);
        fn g_free(mem: *mut c_void);
        fn g_error_free(error: *mut GError);
    }

    fn parse_rank_overrides(spec: &str) -> Vec<(String, c_uint)> {
        spec.split(',')
            .filter_map(|entry| {
                let entry = entry.trim();
                if entry.is_empty() {
                    return None;
                }
                let (name, rank) = entry.split_once(':').unwrap_or((entry, "0"));
                let name = name.trim();
                if name.is_empty() {
                    return None;
                }
                Some((name.to_string(), rank.trim().parse().unwrap_or(0)))
            })
            .collect()
    }

    fn apply_rank_overrides(spec: &str) {
        for (name, rank) in parse_rank_overrides(spec) {
            let Ok(name) = CString::new(name) else {
                continue;
            };
            // SAFETY: the registry singleton and looked-up feature pointers are
            // live GStreamer objects; the feature reference is released once.
            unsafe {
                let registry = gst_registry_get();
                if registry.is_null() {
                    continue;
                }
                let feature = gst_registry_lookup_feature(registry, name.as_ptr());
                if feature.is_null() {
                    continue;
                }
                gst_plugin_feature_set_rank(feature, rank);
                gst_object_unref(feature.cast::<GstObject>());
            }
        }
    }

    fn ensure_initialized() -> Result<(), String> {
        static INIT: OnceLock<Result<(), String>> = OnceLock::new();
        INIT.get_or_init(|| {
            let mut error: *mut GError = ptr::null_mut();
            // SAFETY: null argc/argv select defaults and GStreamer writes only
            // into the owned error slot when initialization fails.
            let ok = unsafe { gst_init_check(ptr::null_mut(), ptr::null_mut(), &mut error) };
            if ok != 0 {
                // Keep decode off the NVIDIA dGPU without mutating the
                // process environment or relying on GStreamer child processes.
                apply_rank_overrides(GST_DECODER_RANK);
                Ok(())
            } else {
                Err(take_gerror(error).unwrap_or_else(|| "GStreamer init failed".to_string()))
            }
        })
        .clone()
    }

    fn take_gerror(error: *mut GError) -> Option<String> {
        if error.is_null() {
            return None;
        }
        // SAFETY: error is non-null and came from a GStreamer call; its message
        // stays valid until g_error_free.
        let message = unsafe {
            let message = if (*error).message.is_null() {
                "GStreamer error".to_string()
            } else {
                CStr::from_ptr((*error).message)
                    .to_string_lossy()
                    .into_owned()
            };
            g_error_free(error);
            message
        };
        Some(message)
    }

    fn set_string(object: *mut c_void, name: &CStr, value: &CStr) {
        // SAFETY: object is a live GObject, name is NUL-terminated and value is
        // a live C string for the variadic property setter.
        unsafe {
            g_object_set(object, name.as_ptr(), value.as_ptr(), ptr::null::<c_void>());
        }
    }

    fn set_double(object: *mut c_void, name: &CStr, value: f64) {
        // SAFETY: object is a live GObject and the property expects a double.
        unsafe {
            g_object_set(object, name.as_ptr(), value, ptr::null::<c_void>());
        }
    }

    fn set_bool(object: *mut c_void, name: &CStr, value: bool) {
        let value: c_int = if value { 1 } else { 0 };
        // SAFETY: object is a live GObject and the property expects a gboolean.
        unsafe {
            g_object_set(object, name.as_ptr(), value, ptr::null::<c_void>());
        }
    }

    fn set_uint(object: *mut c_void, name: &CStr, value: c_uint) {
        // SAFETY: object is a live GObject and the property expects a guint.
        unsafe {
            g_object_set(object, name.as_ptr(), value, ptr::null::<c_void>());
        }
    }

    fn set_object(object: *mut c_void, name: &CStr, value: *mut c_void) {
        // SAFETY: both pointers are live GObjects owned by the pipeline.
        unsafe {
            g_object_set(object, name.as_ptr(), value, ptr::null::<c_void>());
        }
    }

    fn make_element(factory: &CStr, name: Option<&CStr>) -> Result<NonNull<GstElement>, String> {
        let name = name.map_or(ptr::null(), |name| name.as_ptr());
        // SAFETY: factory and name are live NUL-terminated strings; null means
        // an unnamed element and the result is checked before use.
        let ptr = unsafe { gst_element_factory_make(factory.as_ptr(), name) };
        NonNull::new(ptr).ok_or_else(|| {
            format!(
                "GStreamer element unavailable: {}",
                factory.to_string_lossy()
            )
        })
    }

    fn make_factory(name: &str) -> Result<CString, String> {
        CString::new(name).map_err(|_| "GStreamer element name contains a NUL".to_string())
    }

    struct PipelineHandle {
        element: NonNull<GstElement>,
        bus: NonNull<GstBus>,
        appsink: Option<NonNull<GstElement>>,
    }

    impl Drop for PipelineHandle {
        fn drop(&mut self) {
            // SAFETY: element and bus are owned references created by the
            // pipeline constructor; each is unreferenced exactly once here.
            unsafe {
                gst_bus_set_flushing(self.bus.as_ptr(), 1);
                let _ = gst_element_set_state(self.element.as_ptr(), GST_STATE_NULL);
                gst_object_unref(self.bus.as_ptr().cast());
                gst_object_unref(self.element.as_ptr().cast());
            }
        }
    }

    fn create_pipeline(
        options: &GStreamerOptions,
        uri: &str,
        volume: f64,
        muted: bool,
        playing: bool,
    ) -> Result<PipelineHandle, String> {
        let pipeline_factory = make_factory(PIPELINE_FACTORY)?;
        let pipe = make_element(&pipeline_factory, Some(c"tinshell-media-pipeline"))?;
        // SAFETY: pipe is a live newly created element; the returned bus
        // reference is owned and checked below.
        let bus_ptr = unsafe { gst_element_get_bus(pipe.as_ptr()) };
        let Some(bus) = NonNull::new(bus_ptr) else {
            // SAFETY: pipe has not been wrapped in the handle yet, so this is
            // its only owned reference.
            unsafe { gst_object_unref(pipe.as_ptr().cast()) };
            return Err("playbin3 bus unavailable".to_string());
        };
        let mut handle = PipelineHandle {
            element: pipe,
            bus,
            appsink: None,
        };
        set_bool(pipe.as_ptr().cast(), c"force-aspect-ratio", true);
        set_uint(pipe.as_ptr().cast(), c"flags", options.play_flags().bits());

        if options.video {
            match &options.video_sink {
                VideoSinkConfig::Disabled => {}
                VideoSinkConfig::Appsink => {
                    let sink = make_element(c"appsink", Some(c"tinshell-video-sink"))?;
                    // SAFETY: sink is a live appsink owned by this pipeline.
                    unsafe {
                        gst_app_sink_set_max_buffers(sink.as_ptr().cast(), 2);
                        gst_app_sink_set_drop(sink.as_ptr().cast(), 1);
                        gst_app_sink_set_emit_signals(sink.as_ptr().cast(), 0);
                    }
                    set_bool(sink.as_ptr().cast(), c"sync", options.sync);
                    let caps_text = make_factory(&options.video_caps)?;
                    // SAFETY: caps_text is a live NUL-terminated string and the
                    // returned caps reference is checked.
                    let caps = unsafe { gst_caps_from_string(caps_text.as_ptr()) };
                    if caps.is_null() {
                        // SAFETY: sink has not been attached to the pipeline, so
                        // this drops its only owned reference.
                        unsafe { gst_object_unref(sink.as_ptr().cast()) };
                        return Err(format!("invalid video caps: {}", options.video_caps));
                    }
                    // SAFETY: sink is live and takes its own caps reference, so
                    // the caller's reference is unreferenced afterwards.
                    unsafe {
                        gst_app_sink_set_caps(sink.as_ptr().cast(), caps);
                        gst_caps_unref(caps);
                    }
                    set_object(
                        pipe.as_ptr().cast(),
                        c"video-sink",
                        sink.as_ptr().cast::<c_void>(),
                    );
                    handle.appsink = Some(sink);
                }
                VideoSinkConfig::Element(factory) => {
                    let factory = make_factory(factory)?;
                    let sink = make_element(&factory, Some(c"tinshell-video-sink"))?;
                    set_bool(sink.as_ptr().cast(), c"sync", options.sync);
                    set_object(
                        pipe.as_ptr().cast(),
                        c"video-sink",
                        sink.as_ptr().cast::<c_void>(),
                    );
                }
            }
        }

        if options.audio
            && let AudioSinkConfig::Element(factory) = &options.audio_sink
        {
            let factory = make_factory(factory)?;
            let sink = make_element(&factory, Some(c"tinshell-audio-sink"))?;
            set_bool(sink.as_ptr().cast(), c"sync", options.sync);
            set_object(
                pipe.as_ptr().cast(),
                c"audio-sink",
                sink.as_ptr().cast::<c_void>(),
            );
        }

        let uri = CString::new(uri).map_err(|_| "media URI contains a NUL".to_string())?;
        set_string(pipe.as_ptr().cast(), c"uri", &uri);
        set_double(pipe.as_ptr().cast(), c"volume", volume);
        set_bool(pipe.as_ptr().cast(), c"mute", muted);
        let state = if playing {
            GST_STATE_PLAYING
        } else {
            GST_STATE_PAUSED
        };
        // SAFETY: pipe is a live playbin3 element and the state is one of the
        // GStreamer state constants.
        let result = unsafe { gst_element_set_state(pipe.as_ptr(), state) };
        if result == GST_STATE_CHANGE_FAILURE {
            return Err(format!("playbin3 failed to enter {state} state"));
        }
        Ok(handle)
    }

    enum ParsedMessage {
        Eos,
        Error(String),
        Tags(StreamTags),
        StateChanged { playing: bool },
        AsyncDone,
        Ignore,
    }

    fn parse_message(message: *mut GstMessage, pipe: *mut GstElement) -> ParsedMessage {
        // SAFETY: message is a live GstMessage owned by the caller.
        let message_type = unsafe { (*message).message_type };
        match message_type {
            GST_MESSAGE_EOS => ParsedMessage::Eos,
            GST_MESSAGE_ERROR => {
                let mut error: *mut GError = ptr::null_mut();
                let mut debug: *mut c_char = ptr::null_mut();
                // SAFETY: message is a live error message and both out slots
                // point to owned locals that GStreamer fills with owned values.
                unsafe { gst_message_parse_error(message, &mut error, &mut debug) };
                if !debug.is_null() {
                    // SAFETY: debug is the GStreamer-allocated string from the
                    // call above and is freed exactly once.
                    unsafe { g_free(debug.cast()) };
                }
                let text = take_gerror(error).unwrap_or_else(|| "GStreamer error".to_string());
                ParsedMessage::Error(text)
            }
            GST_MESSAGE_TAG => {
                let mut list: *mut GstTagList = ptr::null_mut();
                // SAFETY: message is a live tag message and the out slot is an
                // owned local that receives an owned tag-list reference.
                unsafe { gst_message_parse_tag(message, &mut list) };
                if list.is_null() {
                    return ParsedMessage::Ignore;
                }
                let tags = parse_tags(list);
                // SAFETY: list is the owned reference returned above and is
                // unreferenced exactly once after parsing.
                unsafe { gst_mini_object_unref(list.cast()) };
                if tags.title.is_none()
                    && tags.artist.is_none()
                    && tags.album.is_none()
                    && tags.art.is_none()
                {
                    ParsedMessage::Ignore
                } else {
                    ParsedMessage::Tags(tags)
                }
            }
            GST_MESSAGE_STATE_CHANGED => {
                let mut old_state: c_int = 0;
                let mut new_state: c_int = 0;
                let mut pending: c_int = 0;
                // SAFETY: message is a live state-changed message and all out
                // slots are valid writable locals.
                unsafe {
                    gst_message_parse_state_changed(
                        message,
                        &mut old_state,
                        &mut new_state,
                        &mut pending,
                    )
                };
                // SAFETY: message is live and its src field is a borrowed pointer
                // valid for the duration of the message.
                let src = unsafe { (*message).src };
                if src.cast() != pipe {
                    return ParsedMessage::Ignore;
                }
                ParsedMessage::StateChanged {
                    playing: new_state == GST_STATE_PLAYING,
                }
            }
            GST_MESSAGE_ASYNC_DONE => ParsedMessage::AsyncDone,
            _ => ParsedMessage::Ignore,
        }
    }

    fn parse_tags(list: *mut GstTagList) -> StreamTags {
        let mut tags = StreamTags {
            title: tag_string(list, c"title"),
            artist: tag_string(list, c"artist"),
            album: tag_string(list, c"album"),
            art: None,
        };
        let sample = tag_sample(list, c"image").or_else(|| tag_sample(list, c"preview-image"));
        if let Some(sample) = sample {
            tags.art = sample_art(sample);
            // SAFETY: sample is the owned reference returned by tag_sample and
            // is unreferenced exactly once.
            unsafe { gst_sample_unref(sample) };
        }
        tags
    }

    fn tag_string(list: *mut GstTagList, tag: &CStr) -> Option<String> {
        let mut value: *mut c_char = ptr::null_mut();
        // SAFETY: list is a live tag list, tag is NUL-terminated and value is an
        // out slot for a GStreamer-allocated string.
        let found = unsafe { gst_tag_list_get_string(list, tag.as_ptr(), &mut value) };
        if found == 0 || value.is_null() {
            if !value.is_null() {
                // SAFETY: value is the GStreamer-allocated string from the call
                // above and is freed once.
                unsafe { g_free(value.cast()) };
            }
            return None;
        }
        // SAFETY: value is a non-null NUL-terminated string owned until g_free.
        let text = unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: value is the allocation returned by the tag getter and is
        // freed exactly once after copying.
        unsafe { g_free(value.cast()) };
        (!text.is_empty()).then_some(text)
    }

    fn tag_sample(list: *mut GstTagList, tag: &CStr) -> Option<*mut GstSample> {
        let mut sample: *mut GstSample = ptr::null_mut();
        // SAFETY: list is a live tag list, tag is NUL-terminated and sample is an
        // out slot for an owned sample reference.
        let found = unsafe { gst_tag_list_get_sample(list, tag.as_ptr(), &mut sample) };
        (found != 0 && !sample.is_null()).then_some(sample)
    }

    fn sample_bytes(sample: *mut GstSample) -> Option<Vec<u8>> {
        // SAFETY: sample is a live sample; its buffer is borrowed from it.
        let buffer = unsafe { gst_sample_get_buffer(sample) };
        if buffer.is_null() {
            return None;
        }
        let mut info = GstMapInfo::default();
        // SAFETY: buffer is live, info is a writable map struct and read-only
        // mapping is requested; a zero return means the map was not created.
        if unsafe { gst_buffer_map(buffer, &mut info, GST_MAP_READ) } == 0 {
            return None;
        }
        let bytes = if info.data.is_null() || info.size == 0 {
            Vec::new()
        } else {
            // SAFETY: a successful map leaves data pointing to at least size
            // readable bytes until the matching unmap.
            unsafe { std::slice::from_raw_parts(info.data, info.size) }.to_vec()
        };
        // SAFETY: info is the live mapping created by gst_buffer_map above.
        unsafe { gst_buffer_unmap(buffer, &mut info) };
        Some(bytes)
    }

    fn sample_art(sample: *mut GstSample) -> Option<Frame> {
        let bytes = sample_bytes(sample)?;
        crate::cover_art::cover_art_from_bytes(&bytes).map(crate::cover_art::CoverArt::into_frame)
    }

    fn sample_frame(sample: *mut GstSample) -> Option<Frame> {
        // SAFETY: sample is a live sample; caps are borrowed from it.
        let caps = unsafe { gst_sample_get_caps(sample) };
        if caps.is_null() {
            return None;
        }
        // SAFETY: caps is live and index zero is valid only when the structure
        // pointer returned is checked for null.
        let structure = unsafe { gst_caps_get_structure(caps, 0) };
        if structure.is_null() {
            return None;
        }
        // SAFETY: structure is live and field is a NUL-terminated string; the
        // returned string is borrowed and checked before reading.
        let format = unsafe { gst_structure_get_string(structure, c"format".as_ptr()) };
        // SAFETY: format is non-null and points to a NUL-terminated string owned
        // by the live structure.
        if format.is_null() || unsafe { CStr::from_ptr(format) }.to_bytes() != b"RGBA" {
            return None;
        }
        let mut width: c_int = 0;
        let mut height: c_int = 0;
        // SAFETY: structure is live, the field names are NUL-terminated and the
        // out slots are writable locals.
        unsafe {
            gst_structure_get_int(structure, c"width".as_ptr(), &mut width);
            gst_structure_get_int(structure, c"height".as_ptr(), &mut height);
        }
        if width <= 0 || height <= 0 {
            return None;
        }
        // SAFETY: sample is live; its buffer is borrowed from it.
        let buffer = unsafe { gst_sample_get_buffer(sample) };
        if buffer.is_null() {
            return None;
        }
        let mut info = GstMapInfo::default();
        // SAFETY: buffer is live, info is a writable map struct and read-only
        // mapping is requested; a zero return means the map was not created.
        if unsafe { gst_buffer_map(buffer, &mut info, GST_MAP_READ) } == 0 {
            return None;
        }
        let width = width as usize;
        let height = height as usize;
        let row_bytes = width * 4;
        let frame = if info.data.is_null() || info.size < row_bytes * height {
            None
        } else {
            let stride = if info.size % height == 0 {
                info.size / height
            } else {
                row_bytes
            };
            if stride < row_bytes {
                None
            } else {
                let mut rgba = Vec::with_capacity(row_bytes * height);
                for row in 0..height {
                    let start = row * stride;
                    // SAFETY: the map covers row_bytes * height bytes and
                    // stride >= row_bytes, so each offset and length stays in bounds.
                    let slice =
                        unsafe { std::slice::from_raw_parts(info.data.add(start), row_bytes) };
                    rgba.extend_from_slice(slice);
                }
                Some(Frame {
                    width: width as u32,
                    height: height as u32,
                    rgba,
                })
            }
        };
        // SAFETY: info is the live mapping created by gst_buffer_map above.
        unsafe { gst_buffer_unmap(buffer, &mut info) };
        frame
    }

    pub struct GStreamerBackend {
        options: GStreamerOptions,
        pipeline: Option<PipelineHandle>,
        playing: bool,
        reported_playing: bool,
        uri: Option<String>,
        volume: f64,
        muted: bool,
        pending: Vec<BackendEvent>,
        preroll_needed: bool,
        prerolled: bool,
        pending_seek: Option<(u64, f64)>,
        shutdown: bool,
    }

    impl GStreamerBackend {
        pub fn new(options: GStreamerOptions) -> Result<Self, String> {
            ensure_initialized()?;
            Ok(Self {
                options,
                pipeline: None,
                playing: false,
                reported_playing: false,
                uri: None,
                volume: 1.0,
                muted: false,
                pending: Vec::new(),
                preroll_needed: true,
                prerolled: false,
                pending_seek: None,
                shutdown: false,
            })
        }

        pub fn options(&self) -> &GStreamerOptions {
            &self.options
        }

        pub fn play_flags(&self) -> super::PlayFlags {
            self.options.play_flags()
        }

        pub fn video_caps(&self) -> &str {
            &self.options.video_caps
        }

        pub fn uri(&self) -> Option<&str> {
            self.uri.as_deref()
        }

        pub fn volume(&self) -> f64 {
            self.volume
        }

        pub fn muted(&self) -> bool {
            self.muted
        }

        pub fn is_playing(&self) -> bool {
            self.playing
        }

        fn load_inner(&mut self, uri: &str, playing: bool) -> Result<(), String> {
            if self.shutdown {
                return Err("GStreamer backend shut down".to_string());
            }
            self.pipeline = None;
            self.pending.clear();
            self.reported_playing = false;
            self.preroll_needed = true;
            self.prerolled = false;
            self.pending_seek = None;
            self.playing = playing;
            let pipeline = create_pipeline(&self.options, uri, self.volume, self.muted, playing)?;
            self.pipeline = Some(pipeline);
            self.uri = Some(uri.to_string());
            Ok(())
        }

        fn seek_pipeline(&mut self, position_ns: u64, rate: f64) -> Result<(), String> {
            let Some(pipeline) = self.pipeline.as_ref() else {
                return Ok(());
            };
            let rate = if rate.is_finite() && rate != 0.0 {
                rate
            } else {
                1.0
            };
            let position = i64::try_from(position_ns).unwrap_or(i64::MAX);
            self.preroll_needed = true;
            // SAFETY: pipeline.element is a live element and all arguments are
            // plain values matching the seek signature.
            let ok = unsafe {
                gst_element_seek(
                    pipeline.element.as_ptr(),
                    rate,
                    GST_FORMAT_TIME,
                    GST_SEEK_FLAG_FLUSH | GST_SEEK_FLAG_ACCURATE,
                    GST_SEEK_TYPE_SET,
                    position,
                    GST_SEEK_TYPE_NONE,
                    -1,
                )
            };
            if ok == 0 {
                return Err("GStreamer seek failed".to_string());
            }
            Ok(())
        }

        fn pull_video_frames(&mut self, events: &mut Vec<BackendEvent>) {
            let Some(sink) = self.pipeline.as_ref().and_then(|pipeline| pipeline.appsink) else {
                return;
            };
            let sink_ptr: *mut GstAppSink = sink.as_ptr().cast();
            let mut latest: *mut GstSample = ptr::null_mut();
            for _ in 0..4 {
                // SAFETY: sink_ptr is the live appsink owned by the pipeline;
                // zero timeout returns null when no sample is ready.
                let sample = unsafe { gst_app_sink_try_pull_sample(sink_ptr, 0) };
                if sample.is_null() {
                    break;
                }
                if !latest.is_null() {
                    // SAFETY: latest is a previously pulled owned sample replaced
                    // by the newer sample.
                    unsafe { gst_sample_unref(latest) };
                }
                latest = sample;
            }
            if latest.is_null() && self.preroll_needed {
                // SAFETY: sink_ptr is the live appsink; zero timeout returns null
                // when no preroll sample is ready.
                latest = unsafe { gst_app_sink_try_pull_preroll(sink_ptr, 0) };
            }
            if latest.is_null() {
                return;
            }
            let frame = sample_frame(latest);
            // SAFETY: latest is the final owned sample pulled above and is
            // unreferenced exactly once.
            unsafe { gst_sample_unref(latest) };
            if let Some(frame) = frame {
                self.preroll_needed = false;
                events.push(BackendEvent::VideoFrame(frame));
            }
        }

        fn poll_gstreamer(&mut self, events: &mut Vec<BackendEvent>) {
            let (bus, pipe) = match self.pipeline.as_ref() {
                Some(pipeline) => (pipeline.bus.as_ptr(), pipeline.element.as_ptr()),
                None => return,
            };
            loop {
                // SAFETY: bus is the live pipeline bus; zero timeout returns null
                // when no matching message is queued.
                let message = unsafe { gst_bus_timed_pop_filtered(bus, 0, MESSAGE_MASK) };
                if message.is_null() {
                    break;
                }
                let parsed = parse_message(message, pipe);
                // SAFETY: message is the owned reference returned above and is
                // unreferenced exactly once after parsing.
                unsafe { gst_mini_object_unref(message.cast()) };
                match parsed {
                    ParsedMessage::Eos => events.push(BackendEvent::EndOfStream),
                    ParsedMessage::Error(message) => {
                        self.playing = false;
                        events.push(BackendEvent::Error(message));
                    }
                    ParsedMessage::Tags(tags) => events.push(BackendEvent::Tags(tags)),
                    ParsedMessage::StateChanged { playing } => {
                        if playing != self.reported_playing {
                            self.reported_playing = playing;
                            self.playing = playing;
                            events.push(BackendEvent::StateChanged { playing });
                        }
                    }
                    ParsedMessage::AsyncDone => {
                        if !self.prerolled {
                            self.prerolled = true;
                            if let Some((position_ns, rate)) = self.pending_seek.take() {
                                if let Err(message) = self.seek_pipeline(position_ns, rate) {
                                    events.push(BackendEvent::Error(message));
                                    events.push(BackendEvent::AsyncDone);
                                }
                                continue;
                            }
                        }
                        events.push(BackendEvent::AsyncDone);
                    }
                    ParsedMessage::Ignore => {}
                }
            }
            self.pull_video_frames(events);
        }
    }

    impl PlaybackBackend for GStreamerBackend {
        fn load(&mut self, uri: &str) -> Result<(), String> {
            self.load_inner(uri, true)
        }

        fn load_paused(&mut self, uri: &str) -> Result<(), String> {
            self.load_inner(uri, false)
        }

        fn set_playing(&mut self, playing: bool) {
            let Some(pipeline) = self.pipeline.as_ref() else {
                return;
            };
            let state = if playing {
                GST_STATE_PLAYING
            } else {
                GST_STATE_PAUSED
            };
            // SAFETY: pipeline.element is a live element and state is one of the
            // GStreamer state constants.
            let result = unsafe { gst_element_set_state(pipeline.element.as_ptr(), state) };
            if result == GST_STATE_CHANGE_FAILURE {
                self.pending.push(BackendEvent::Error(format!(
                    "GStreamer failed to change state to {state}"
                )));
                return;
            }
            self.playing = playing;
        }

        fn stop(&mut self) {
            self.pipeline = None;
            self.playing = false;
            self.reported_playing = false;
            self.preroll_needed = true;
            self.prerolled = false;
            self.pending_seek = None;
            self.uri = None;
        }

        fn seek(&mut self, position_ns: u64, rate: f64) {
            if !self.prerolled {
                self.pending_seek = Some((position_ns, rate));
                return;
            }
            if let Err(message) = self.seek_pipeline(position_ns, rate) {
                self.pending.push(BackendEvent::Error(message));
            }
        }

        fn set_volume(&mut self, volume: f64) {
            self.volume = volume.clamp(0.0, 1.0);
            if let Some(pipeline) = self.pipeline.as_ref() {
                set_double(pipeline.element.as_ptr().cast(), c"volume", self.volume);
            }
        }

        fn set_mute(&mut self, muted: bool) {
            self.muted = muted;
            if let Some(pipeline) = self.pipeline.as_ref() {
                set_bool(pipeline.element.as_ptr().cast(), c"mute", muted);
            }
        }

        fn query_position_ns(&self) -> Option<u64> {
            let pipeline = self.pipeline.as_ref()?;
            let mut position: i64 = 0;
            // SAFETY: pipeline.element is a live element and position is a
            // writable local for the query result.
            let ok = unsafe {
                gst_element_query_position(
                    pipeline.element.as_ptr(),
                    GST_FORMAT_TIME,
                    &mut position,
                )
            };
            (ok != 0 && position >= 0 && position as u64 != GST_CLOCK_TIME_NONE)
                .then_some(position as u64)
        }

        fn query_duration_ns(&self) -> Option<u64> {
            let pipeline = self.pipeline.as_ref()?;
            let mut duration: i64 = 0;
            // SAFETY: pipeline.element is a live element and duration is a
            // writable local for the query result.
            let ok = unsafe {
                gst_element_query_duration(
                    pipeline.element.as_ptr(),
                    GST_FORMAT_TIME,
                    &mut duration,
                )
            };
            (ok != 0 && duration >= 0 && duration as u64 != GST_CLOCK_TIME_NONE)
                .then_some(duration as u64)
        }

        fn poll(&mut self) -> Vec<BackendEvent> {
            let mut events = std::mem::take(&mut self.pending);
            if !self.shutdown {
                self.poll_gstreamer(&mut events);
            }
            events
        }

        fn shutdown(&mut self) {
            self.pipeline = None;
            self.playing = false;
            self.reported_playing = false;
            self.prerolled = false;
            self.pending_seek = None;
            self.uri = None;
            self.pending.clear();
            self.shutdown = true;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::gstreamer::{
            AudioSinkConfig, DEFAULT_PLAY_FLAGS, DEFAULT_VIDEO_CAPS, GStreamerOptions, PlayFlags,
            VideoSinkConfig,
        };
        use crate::pipeline::file_uri;
        use std::fs;
        use std::path::PathBuf;
        use std::time::{Duration, Instant};

        fn scratch(name: &str) -> PathBuf {
            let dir = PathBuf::from("/tmp/quincy-scratch")
                .join(format!("gstreamer-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn decode_base64(text: &str) -> Vec<u8> {
            fn value(byte: u8) -> Option<u8> {
                match byte {
                    b'A'..=b'Z' => Some(byte - b'A'),
                    b'a'..=b'z' => Some(byte - b'a' + 26),
                    b'0'..=b'9' => Some(byte - b'0' + 52),
                    b'+' => Some(62),
                    b'/' => Some(63),
                    _ => None,
                }
            }
            let bytes: Vec<u8> = text
                .bytes()
                .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
                .collect();
            let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
            for chunk in bytes.chunks(4) {
                let mut buffer = 0u32;
                for (index, byte) in chunk.iter().enumerate() {
                    let Some(value) = value(*byte) else {
                        continue;
                    };
                    buffer |= u32::from(value) << (18 - index * 6);
                }
                out.push((buffer >> 16) as u8);
                if chunk.len() > 2 {
                    out.push((buffer >> 8) as u8);
                }
                if chunk.len() > 3 {
                    out.push(buffer as u8);
                }
            }
            out
        }

        fn wav_bytes(duration_ms: u32) -> Vec<u8> {
            let rate = 8000u32;
            let samples = rate * duration_ms / 1000;
            let data_len = samples * 2;
            let mut bytes = Vec::with_capacity(44 + data_len as usize);
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
            bytes.extend_from_slice(b"WAVEfmt ");
            bytes.extend_from_slice(&16u32.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&rate.to_le_bytes());
            bytes.extend_from_slice(&(rate * 2).to_le_bytes());
            bytes.extend_from_slice(&2u16.to_le_bytes());
            bytes.extend_from_slice(&16u16.to_le_bytes());
            bytes.extend_from_slice(b"data");
            bytes.extend_from_slice(&data_len.to_le_bytes());
            for _ in 0..samples {
                bytes.extend_from_slice(&0i16.to_le_bytes());
            }
            bytes
        }

        fn headless_audio() -> GStreamerOptions {
            GStreamerOptions {
                audio: true,
                video: false,
                text: false,
                video_sink: VideoSinkConfig::Disabled,
                audio_sink: AudioSinkConfig::Element("fakesink".to_string()),
                video_caps: DEFAULT_VIDEO_CAPS.to_string(),
                sync: true,
            }
        }

        fn get_uint(object: *mut GstElement, name: &CStr) -> c_uint {
            let mut value: c_uint = 0;
            // SAFETY: object is a live element, name is a valid property name
            // and value is a writable out slot of the expected type.
            unsafe {
                g_object_get(
                    object.cast(),
                    name.as_ptr(),
                    &mut value as *mut c_uint,
                    ptr::null::<c_void>(),
                );
            }
            value
        }

        fn get_double(object: *mut GstElement, name: &CStr) -> f64 {
            let mut value = 0.0f64;
            // SAFETY: object is a live element, name is a valid property name
            // and value is a writable out slot of the expected type.
            unsafe {
                g_object_get(
                    object.cast(),
                    name.as_ptr(),
                    &mut value as *mut f64,
                    ptr::null::<c_void>(),
                );
            }
            value
        }

        fn get_bool(object: *mut GstElement, name: &CStr) -> bool {
            let mut value: c_int = 0;
            // SAFETY: object is a live element, name is a valid property name
            // and value is a writable out slot of the expected type.
            unsafe {
                g_object_get(
                    object.cast(),
                    name.as_ptr(),
                    &mut value as *mut c_int,
                    ptr::null::<c_void>(),
                );
            }
            value != 0
        }

        fn get_string(object: *mut GstElement, name: &CStr) -> Option<String> {
            let mut value: *mut c_char = ptr::null_mut();
            // SAFETY: object is a live element and value is a writable string
            // out slot; the returned string is freed with g_free below.
            unsafe {
                g_object_get(
                    object.cast(),
                    name.as_ptr(),
                    &mut value as *mut *mut c_char,
                    ptr::null::<c_void>(),
                );
                if value.is_null() {
                    return None;
                }
                let text = CStr::from_ptr(value).to_string_lossy().into_owned();
                g_free(value.cast());
                Some(text)
            }
        }

        fn wait_for(
            backend: &mut GStreamerBackend,
            timeout: Duration,
            mut done: impl FnMut(&[BackendEvent]) -> bool,
        ) -> Vec<BackendEvent> {
            let start = Instant::now();
            let mut events = Vec::new();
            while start.elapsed() < timeout {
                let next = backend.poll();
                let finished = done(&next);
                events.extend(next);
                if finished {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            events
        }

        #[test]
        fn ffi_struct_layout_matches_system_headers() {
            assert_eq!(std::mem::size_of::<GstMapInfo>(), 104);
            assert_eq!(std::mem::offset_of!(GstMapInfo, data), 16);
            assert_eq!(std::mem::offset_of!(GstMapInfo, size), 24);
            assert_eq!(std::mem::offset_of!(GstMessage, message_type), 64);
            assert_eq!(std::mem::offset_of!(GstMessage, src), 80);
        }

        #[test]
        fn rank_overrides_parse_names_and_ranks() {
            assert_eq!(
                parse_rank_overrides("nvh264dec:0, nvh265dec:0,avdec_h264:256"),
                vec![
                    ("nvh264dec".to_string(), 0),
                    ("nvh265dec".to_string(), 0),
                    ("avdec_h264".to_string(), 256),
                ]
            );
            assert_eq!(
                parse_rank_overrides("fakesink"),
                vec![("fakesink".to_string(), 0)]
            );
            assert!(parse_rank_overrides(" , ").is_empty());
        }

        #[test]
        fn runtime_rank_overrides_disable_named_features() {
            ensure_initialized().unwrap();
            let name = CString::new("playbin3").unwrap();
            // SAFETY: the registry and feature pointers are live GStreamer
            // objects; the old rank is restored and the reference released.
            unsafe {
                let registry = gst_registry_get();
                assert!(!registry.is_null());
                let feature = gst_registry_lookup_feature(registry, name.as_ptr());
                assert!(!feature.is_null());
                let old_rank = gst_plugin_feature_get_rank(feature);
                gst_plugin_feature_set_rank(feature, 9);
                apply_rank_overrides("playbin3:0");
                assert_eq!(gst_plugin_feature_get_rank(feature), 0);
                gst_plugin_feature_set_rank(feature, old_rank);
                gst_object_unref(feature.cast::<GstObject>());
            }
        }

        #[test]
        fn flags_and_caps_map_options() {
            let defaults = GStreamerOptions::default();
            assert_eq!(defaults.play_flags().bits(), DEFAULT_PLAY_FLAGS);
            assert!(defaults.play_flags().audio());
            assert!(defaults.play_flags().video());
            assert!(defaults.play_flags().text());
            assert_eq!(defaults.video_caps, DEFAULT_VIDEO_CAPS);
            assert_eq!(PlayFlags::DEFAULT.bits(), 0x0717);

            let video_only = PlayFlags::for_options(false, true, false);
            assert!(!video_only.audio());
            assert!(video_only.video());
            assert!(!video_only.text());
            assert_eq!(video_only.bits(), DEFAULT_PLAY_FLAGS & !(2 | 4));

            let audio_only = PlayFlags::for_options(true, false, true);
            assert!(audio_only.audio());
            assert!(!audio_only.video());
            assert!(audio_only.text());
            assert_eq!(audio_only.bits(), DEFAULT_PLAY_FLAGS & !1);
        }

        #[test]
        fn headless_audio_plays_through_state_seek_and_eos() {
            let dir = scratch("audio");
            let path = dir.join("tone.wav");
            fs::write(&path, wav_bytes(500)).unwrap();
            let uri = file_uri(&path.to_string_lossy());
            let options = headless_audio();
            let expected_flags = options.play_flags().bits();
            let mut backend = GStreamerBackend::new(options).unwrap();
            backend.load(&uri).unwrap();
            assert_eq!(backend.uri(), Some(uri.as_str()));
            let pipe = backend.pipeline.as_ref().unwrap().element.as_ptr();
            assert_eq!(get_string(pipe, c"uri").as_deref(), Some(uri.as_str()));
            assert_eq!(get_uint(pipe, c"flags"), expected_flags);
            assert!(get_bool(pipe, c"force-aspect-ratio"));
            assert!((get_double(pipe, c"volume") - 1.0).abs() < 1e-9);
            assert!(!get_bool(pipe, c"mute"));

            let events = wait_for(&mut backend, Duration::from_secs(3), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::StateChanged { playing: true }))
                    && events
                        .iter()
                        .any(|event| matches!(event, BackendEvent::AsyncDone))
            });
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::StateChanged { playing: true }))
            );
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::AsyncDone))
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::Error(_)))
            );

            let duration = backend.query_duration_ns().unwrap_or(0);
            assert!(
                (400_000_000..=600_000_000).contains(&duration),
                "duration was {duration}"
            );
            assert!(backend.query_position_ns().is_some());

            backend.set_playing(false);
            wait_for(&mut backend, Duration::from_secs(2), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::StateChanged { playing: false }))
            });
            assert!(!backend.is_playing());
            backend.set_playing(true);
            wait_for(&mut backend, Duration::from_secs(2), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::StateChanged { playing: true }))
            });
            assert!(backend.is_playing());

            backend.seek(250_000_000, 1.0);
            let events = wait_for(&mut backend, Duration::from_secs(2), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::AsyncDone))
            });
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::Error(_)))
            );
            let position = backend.query_position_ns().unwrap_or(0);
            assert!(
                (150_000_000..=500_000_000).contains(&position),
                "position was {position}"
            );

            backend.set_volume(0.42);
            backend.set_mute(true);
            assert!((backend.volume() - 0.42).abs() < 1e-9);
            assert!(backend.muted());
            let pipeline_volume = get_double(pipe, c"volume");
            assert!(
                (pipeline_volume - 0.42).abs() < 1e-6,
                "volume property was {pipeline_volume}"
            );
            assert!(get_bool(pipe, c"mute"));

            let events = wait_for(&mut backend, Duration::from_secs(3), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::EndOfStream))
            });
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::EndOfStream))
            );

            backend.stop();
            assert_eq!(backend.query_position_ns(), None);
            assert_eq!(backend.query_duration_ns(), None);
            assert!(!backend.is_playing());
            backend.load(&uri).unwrap();
            backend.shutdown();
            assert!(backend.poll().is_empty());
            let _ = fs::remove_dir_all(dir);
        }

        #[test]
        fn paused_load_seeks_after_preroll_to_saved_position() {
            let dir = scratch("paused-seek");
            let path = dir.join("tone.wav");
            fs::write(&path, wav_bytes(500)).unwrap();
            let uri = file_uri(&path.to_string_lossy());
            let mut backend = GStreamerBackend::new(headless_audio()).unwrap();
            backend.load_paused(&uri).unwrap();
            assert!(!backend.is_playing());
            backend.seek(250_000_000, 1.0);
            let events = wait_for(&mut backend, Duration::from_secs(3), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::AsyncDone))
            });
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::Error(_)))
            );
            assert!(!backend.is_playing());
            let position = backend.query_position_ns().unwrap_or(0);
            assert!(
                (150_000_000..=350_000_000).contains(&position),
                "position was {position}"
            );
            backend.shutdown();
            let _ = fs::remove_dir_all(dir);
        }

        #[test]
        fn invalid_media_reports_an_error_and_stop_clears_the_pipeline() {
            let dir = scratch("error");
            let path = dir.join("broken.bin");
            fs::write(&path, b"not a media file").unwrap();
            let uri = file_uri(&path.to_string_lossy());
            let mut backend = GStreamerBackend::new(headless_audio()).unwrap();
            backend.load(&uri).unwrap();
            let events = wait_for(&mut backend, Duration::from_secs(3), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::Error(_)))
            });
            assert!(
                events.iter().any(
                    |event| matches!(event, BackendEvent::Error(message) if !message.is_empty())
                )
            );
            assert!(!backend.is_playing());
            backend.stop();
            assert_eq!(backend.query_position_ns(), None);
            let _ = fs::remove_dir_all(dir);
        }

        #[test]
        fn video_appsink_delivers_rgba_frames_without_audio() {
            const WEBM: &str = "GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQJChYECGFOAZwEAAAAAAAICEU2bdLpNu4tTq4QVSalmU6yBoU27i1OrhBZUrmtTrIHYTbuMU6uEElTDZ1OsggE0TbuMU6uEHFO7a1OsggHs7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmsirXsYMPQkBNgI1MYXZmNjMuMTYuMTAwV0GNTGF2ZjYzLjE2LjEwMESJiEB/QAAAAAAAFlSua9euAQAAAAAAAE7XgQFzxYjc65QNKlSK3ZyBACK1nIN1bmSIgQCGhVZfVlA4g4EBI+ODhB3NZQDgkLCBBLqBApqBAlWwhFW5gQFV7oEA7AEAAAAAAAACAAASVMNn/HNzoGPAgGfImkWjh0VOQ09ERVJEh41MYXZmNjMuMTYuMTAwc3PWY8CLY8WI3OuUDSpUit1nyKFFo4dFTkNPREVSRIeUTGF2YzYzLjI0LjEwMCBsaWJ2cHhnyKFFo4hEVVJBVElPTkSHkzAwOjAwOjAwLjUwMDAwMDAwMAAfQ7Z1sueBAKOtgQAAgDACAJ0BKgQAAgALxwiFhYiFhIg/ggJ09G+dAP7QySMNGv4oea3sHTAAHFO7a5G7j7OBALeK94EB8YIBtfCBAw==";
            let dir = scratch("video");
            let path = dir.join("clip.webm");
            fs::write(&path, decode_base64(WEBM)).unwrap();
            let uri = file_uri(&path.to_string_lossy());
            let options = GStreamerOptions {
                audio: false,
                video: true,
                text: false,
                video_sink: VideoSinkConfig::Appsink,
                audio_sink: AudioSinkConfig::Default,
                video_caps: DEFAULT_VIDEO_CAPS.to_string(),
                sync: false,
            };
            let mut backend = GStreamerBackend::new(options).unwrap();
            assert!(!backend.play_flags().audio());
            assert!(backend.play_flags().video());
            assert!(!backend.play_flags().text());
            let expected_flags = backend.play_flags().bits();
            backend.load(&uri).unwrap();
            let pipe = backend.pipeline.as_ref().unwrap().element.as_ptr();
            assert_eq!(get_uint(pipe, c"flags"), expected_flags);
            assert_eq!(get_string(pipe, c"uri").as_deref(), Some(uri.as_str()));
            let events = wait_for(&mut backend, Duration::from_secs(4), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::VideoFrame(_)))
            });
            let frame = events.iter().find_map(|event| match event {
                BackendEvent::VideoFrame(frame) => Some(frame),
                _ => None,
            });
            let frame = frame.expect("video frame delivered");
            assert_eq!((frame.width, frame.height), (4, 2));
            assert_eq!(frame.rgba.len(), 4 * 2 * 4);
            assert_eq!(frame.rgba[3], 255);
            assert!(
                frame.rgba[0] > 180 && frame.rgba[1] < 80 && frame.rgba[2] < 80,
                "first pixel is not red: {:?}",
                &frame.rgba[..4]
            );
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::Error(_)))
            );

            backend.set_playing(false);
            let _ = wait_for(&mut backend, Duration::from_secs(2), |events| {
                events
                    .iter()
                    .any(|event| matches!(event, BackendEvent::StateChanged { playing: false }))
            });
            std::thread::sleep(Duration::from_millis(50));
            let repeated = backend.poll();
            assert!(
                !repeated
                    .iter()
                    .any(|event| matches!(event, BackendEvent::VideoFrame(_))),
                "paused video poll emitted another frame"
            );
            backend.stop();
            let _ = fs::remove_dir_all(dir);
        }
    }
}

#[cfg(has_gstreamer)]
pub use sys::GStreamerBackend;

#[cfg(not(has_gstreamer))]
mod fallback {
    use super::{GStreamerOptions, PlayFlags};
    use crate::pipeline::{BackendEvent, PlaybackBackend};

    pub struct GStreamerBackend {
        options: GStreamerOptions,
    }

    impl GStreamerBackend {
        pub fn new(_options: GStreamerOptions) -> Result<Self, String> {
            Err("GStreamer libraries unavailable".to_string())
        }

        pub fn options(&self) -> &GStreamerOptions {
            &self.options
        }

        pub fn play_flags(&self) -> PlayFlags {
            self.options.play_flags()
        }

        pub fn video_caps(&self) -> &str {
            &self.options.video_caps
        }

        pub fn uri(&self) -> Option<&str> {
            None
        }

        pub fn volume(&self) -> f64 {
            1.0
        }

        pub fn muted(&self) -> bool {
            false
        }

        pub fn is_playing(&self) -> bool {
            false
        }
    }

    impl PlaybackBackend for GStreamerBackend {
        fn load(&mut self, _uri: &str) -> Result<(), String> {
            Err("GStreamer libraries unavailable".to_string())
        }
        fn set_playing(&mut self, _playing: bool) {}
        fn stop(&mut self) {}
        fn seek(&mut self, _position_ns: u64, _rate: f64) {}
        fn set_volume(&mut self, _volume: f64) {}
        fn set_mute(&mut self, _muted: bool) {}
        fn query_position_ns(&self) -> Option<u64> {
            None
        }
        fn query_duration_ns(&self) -> Option<u64> {
            None
        }
        fn poll(&mut self) -> Vec<BackendEvent> {
            Vec::new()
        }
        fn shutdown(&mut self) {}
    }
}

#[cfg(not(has_gstreamer))]
pub use fallback::GStreamerBackend;
