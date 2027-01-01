// SPDX-License-Identifier: Apache-2.0
// Compatibility behavior derived from Sharp, copyright 2013 Lovell Fuller
// and others. See LICENSE.Sharp and NOTICE.Sharp.
//! Native C boundary. Loaded libraries are trusted, pinned process-lifetime
//! resources; image data is owned by GObject until all native references die.
use crate::render::Error;
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::{Arc, Mutex, OnceLock},
};
type ImagePtr = *mut c_void;
type Init = unsafe extern "C" fn(*const c_char) -> c_int;
type Version = unsafe extern "C" fn() -> *const c_char;
type NewBuffer = unsafe extern "C" fn(*const c_void, usize, *const c_char, ...) -> ImagePtr;
type NewMemory = unsafe extern "C" fn(*const c_void, usize, c_int, c_int, c_int, c_int) -> ImagePtr;
type WriteMemory = unsafe extern "C" fn(ImagePtr, *mut usize) -> *mut c_void;
type Linear =
    unsafe extern "C" fn(ImagePtr, *mut ImagePtr, *const f64, *const f64, c_int, ...) -> c_int;
type Composite = unsafe extern "C" fn(ImagePtr, ImagePtr, *mut ImagePtr, c_int, ...) -> c_int;
type JoinPair = unsafe extern "C" fn(ImagePtr, ImagePtr, *mut ImagePtr, ...) -> c_int;
type CompositeMany =
    unsafe extern "C" fn(*const ImagePtr, *mut ImagePtr, c_int, *const c_int, ...) -> c_int;
type IntArray = unsafe extern "C" fn(*const c_int, c_int) -> *mut c_void;
type Replicate = unsafe extern "C" fn(ImagePtr, *mut ImagePtr, c_int, c_int, ...) -> c_int;
type JpegLoad = unsafe extern "C" fn(*const c_void, usize, *mut ImagePtr, ...) -> c_int;
type FindLoader = unsafe extern "C" fn(*const c_void, usize) -> *const c_char;
type GetInt = unsafe extern "C" fn(ImagePtr) -> c_int;
type GetField = unsafe extern "C" fn(ImagePtr, *const c_char, *mut c_int) -> c_int;
type GetType = unsafe extern "C" fn(ImagePtr, *const c_char) -> usize;
type TypeId = unsafe extern "C" fn() -> usize;
type EnumNick = unsafe extern "C" fn(*const c_char, usize, *const c_char) -> c_int;
type Unary = unsafe extern "C" fn(ImagePtr, *mut ImagePtr, ...) -> c_int;
type WithInt = unsafe extern "C" fn(ImagePtr, *mut ImagePtr, c_int, ...) -> c_int;
type WithDouble = unsafe extern "C" fn(ImagePtr, *mut ImagePtr, f64, ...) -> c_int;
type Extract =
    unsafe extern "C" fn(ImagePtr, *mut ImagePtr, c_int, c_int, c_int, c_int, ...) -> c_int;
type Icc = unsafe extern "C" fn(ImagePtr, *mut ImagePtr, *const c_char, ...) -> c_int;
type Jpeg = unsafe extern "C" fn(ImagePtr, *mut *mut c_void, *mut usize, ...) -> c_int;
type Unref = unsafe extern "C" fn(ImagePtr);
type Free = unsafe extern "C" fn(*mut c_void);
type DataFull = unsafe extern "C" fn(
    ImagePtr,
    *const c_char,
    *mut c_void,
    Option<unsafe extern "C" fn(*mut c_void)>,
);
struct Api {
    _library: &'static libloading::Library,
    path: PathBuf,
    version: String,
    build: ReviewedBuild,
    init: Init,
    new_buffer: NewBuffer,
    new_memory: NewMemory,
    write_memory: WriteMemory,
    linear: Linear,
    join_pair: JoinPair,
    composite: Composite,
    composite_many: CompositeMany,
    double_array: unsafe extern "C" fn(*const f64, c_int) -> *mut c_void,
    flatten: Unary,
    int_array: IntArray,
    area_unref: unsafe extern "C" fn(*mut c_void),
    replicate: Replicate,
    jpeg_load: JpegLoad,
    find_loader: FindLoader,
    width: GetInt,
    bands: GetInt,
    height: GetInt,
    format: GetInt,
    interpretation: GetInt,
    has_alpha: GetInt,
    field: GetField,
    field_type: GetType,
    kernel_type: TypeId,
    precision_type: TypeId,
    interpretation_type: TypeId,
    band_type: TypeId,
    extend_type: TypeId,
    enum_nick: EnumNick,
    autorot: Unary,
    copy_memory: unsafe extern "C" fn(ImagePtr) -> ImagePtr,
    copy: Unary,
    add_alpha: Unary,
    extract_band: WithInt,
    premultiply: Unary,
    unpremultiply: Unary,
    cast: WithInt,
    colourspace: WithInt,
    resize: WithDouble,
    gaussblur: WithDouble,
    extract: Extract,
    embed: Extract,
    icc: Icc,
    jpeg: Jpeg,
    png: Jpeg,
    webp: Option<Jpeg>,
    unref: Unref,
    free: Free,
    set_data: DataFull,
    error: Version,
    clear: unsafe extern "C" fn(),
}
static API: OnceLock<Arc<Api>> = OnceLock::new();
static LOAD: Mutex<()> = Mutex::new(());
unsafe fn symbol<T: Copy>(library: &libloading::Library, name: &[u8]) -> Result<T, Error> {
    Ok(unsafe { *library.get::<T>(name)? })
}
macro_rules! sym {
    ($library:expr,$name:literal) => {
        unsafe { symbol($library, concat!($name, "\0").as_bytes())? }
    };
}
/// Deployment-reviewed build facts, bound to the exact native library digest.
/// Obtain these from the reviewed native build, including its dependency SBOM;
/// never from an HTTP request or an untrusted library-adjacent version report.
/// Hashing the DSO does not authenticate its dynamically loaded dependencies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewedBuild {
    pub vips_version: String,
    pub rsvg_version: [u32; 3],
    pub sha256: [u8; 32],
}
impl ReviewedBuild {
    fn validate(&self) -> Result<(), Error> {
        let numbers = self
            .vips_version
            .split('.')
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()?;
        if numbers.len() != 3 || numbers[0] != 8 || numbers.as_slice() < [8, 18, 3].as_slice() {
            return Err("The patched native image baseline is required".into());
        }
        if self.rsvg_version < [2, 63, 2] {
            return Err("The patched native SVG baseline is required".into());
        }
        Ok(())
    }
    fn verify_file(&self, path: &Path) -> Result<(), Error> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        const MAX_LIBRARY: u64 = 256 * 1024 * 1024;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_LIBRARY {
            return Err("Native image library must be a bounded regular file".into());
        }
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        let mut size = 0u64;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            if size > MAX_LIBRARY {
                return Err("Native image library exceeds byte limit".into());
            }
            digest.update(&buffer[..read]);
        }
        if size != meta.len() || <[u8; 32]>::from(digest.finalize()) != self.sha256 {
            return Err("Native image library differs from its reviewed digest".into());
        }
        Ok(())
    }
}
#[derive(Clone)]
pub struct Vips(Arc<Api>);
impl Vips {
    /// Load one exact, deployment-qualified libvips version for this process.
    /// Native libraries remain loaded for process lifetime: libvips owns worker
    /// threads and operation caches which may outlive an individual Rust handle.
    /// Failed loads are retryable; a successfully loaded ABI cannot be swapped.
    ///
    /// # Safety
    /// `path` must identify a trusted native libvips C ABI build and its dependent
    /// libraries. Loading native code executes it with the process's permissions.
    /// The caller must qualify/package that binary, every dynamically loaded
    /// dependency, the build facts and license notices. Their directories must
    /// remain immutable throughout load and process lifetime (including the
    /// digest-to-dlopen interval); a digest alone does not prevent path races.
    pub unsafe fn load(path: &Path, build: ReviewedBuild) -> Result<Self, Error> {
        if !path.is_absolute() {
            return Err("An absolute qualified libvips path is required".into());
        }
        build.validate()?;
        let path = path.canonicalize()?;
        build.verify_file(&path)?;
        let _guard = LOAD
            .lock()
            .map_err(|_| "Image library initialization failed")?;
        if let Some(api) = API.get() {
            if api.path != path || api.build != build {
                return Err("Another native image ABI is already active".into());
            }
            return Ok(Self(api.clone()));
        }
        // Never unload a native library after its constructors have run. This
        // also protects callbacks and native threads on a partially failed load.
        let library = Box::leak(Box::new(unsafe { libloading::Library::new(&path)? }));
        let version: Version = sym!(library, "vips_version_string");
        let version = unsafe { CStr::from_ptr(version()) }.to_str()?.to_owned();
        if version != build.vips_version {
            return Err("Native image library differs from its qualified version".into());
        }
        // Some reviewed builds hide librsvg's globals. The digest-bound SBOM is
        // required on every platform; where exported, cross-check actual values.
        let globals = [
            b"rsvg_major_version\0".as_slice(),
            b"rsvg_minor_version\0".as_slice(),
            b"rsvg_micro_version\0".as_slice(),
        ];
        let exported = globals
            .iter()
            .map(|name| unsafe { symbol::<*const c_uint>(library, name) })
            .collect::<Vec<_>>();
        if exported.iter().any(Result::is_ok) {
            let actual = exported
                .into_iter()
                .map(|v| v.map(|ptr| unsafe { *ptr }))
                .collect::<Result<Vec<_>, _>>()?;
            if actual.as_slice() != build.rsvg_version {
                return Err("Native SVG library differs from its reviewed version".into());
            }
        }
        let api = Api {
            _library: library,
            path,
            version,
            build,
            init: sym!(library, "vips_init"),
            new_buffer: sym!(library, "vips_image_new_from_buffer"),
            new_memory: sym!(library, "vips_image_new_from_memory"),
            write_memory: sym!(library, "vips_image_write_to_memory"),
            linear: sym!(library, "vips_linear"),
            join_pair: sym!(library, "vips_bandjoin2"),
            composite: sym!(library, "vips_composite2"),
            composite_many: sym!(library, "vips_composite"),
            double_array: sym!(library, "vips_array_double_new"),
            flatten: sym!(library, "vips_flatten"),
            int_array: sym!(library, "vips_array_int_new"),
            area_unref: sym!(library, "vips_area_unref"),
            replicate: sym!(library, "vips_replicate"),
            jpeg_load: sym!(library, "vips_jpegload_buffer"),
            find_loader: sym!(library, "vips_foreign_find_load_buffer"),
            width: sym!(library, "vips_image_get_width"),
            bands: sym!(library, "vips_image_get_bands"),
            height: sym!(library, "vips_image_get_height"),
            format: sym!(library, "vips_image_get_format"),
            interpretation: sym!(library, "vips_image_get_interpretation"),
            has_alpha: sym!(library, "vips_image_hasalpha"),
            field: sym!(library, "vips_image_get_int"),
            field_type: sym!(library, "vips_image_get_typeof"),
            kernel_type: sym!(library, "vips_kernel_get_type"),
            precision_type: sym!(library, "vips_precision_get_type"),
            interpretation_type: sym!(library, "vips_interpretation_get_type"),
            band_type: sym!(library, "vips_band_format_get_type"),
            extend_type: sym!(library, "vips_extend_get_type"),
            enum_nick: sym!(library, "vips_enum_from_nick"),
            autorot: sym!(library, "vips_autorot"),
            copy_memory: sym!(library, "vips_image_copy_memory"),
            copy: sym!(library, "vips_copy"),
            add_alpha: sym!(library, "vips_addalpha"),
            extract_band: sym!(library, "vips_extract_band"),
            premultiply: sym!(library, "vips_premultiply"),
            unpremultiply: sym!(library, "vips_unpremultiply"),
            cast: sym!(library, "vips_cast"),
            colourspace: sym!(library, "vips_colourspace"),
            resize: sym!(library, "vips_resize"),
            gaussblur: sym!(library, "vips_gaussblur"),
            extract: sym!(library, "vips_extract_area"),
            embed: sym!(library, "vips_embed"),
            icc: sym!(library, "vips_icc_transform"),
            jpeg: sym!(library, "vips_jpegsave_buffer"),
            png: sym!(library, "vips_pngsave_buffer"),
            webp: unsafe { symbol(library, b"vips_webpsave_buffer\0") }.ok(),
            unref: sym!(library, "g_object_unref"),
            free: sym!(library, "g_free"),
            set_data: sym!(library, "g_object_set_data_full"),
            error: sym!(library, "vips_error_buffer"),
            clear: sym!(library, "vips_error_clear"),
        };
        api.check(unsafe { (api.init)(c"ubeeq-image".as_ptr()) })?;
        let api = Arc::new(api);
        let _ = API.set(api.clone());
        Ok(Self(api))
    }
    pub fn version(&self) -> &str {
        &self.0.version
    }
    /// Digest verified during loading, for versioning derived image cache entries.
    pub fn library_sha256(&self) -> [u8; 32] {
        self.0.build.sha256
    }
    pub fn rsvg_version(&self) -> [u32; 3] {
        self.0.build.rsvg_version
    }
}
impl Api {
    fn check(&self, status: c_int) -> Result<(), Error> {
        if status == 0 {
            return Ok(());
        }
        let message = unsafe { CStr::from_ptr((self.error)()) }
            .to_string_lossy()
            .into_owned();
        unsafe { (self.clear)() };
        Err(format!("Native image operation failed: {message}").into())
    }
    fn enum_value(&self, kind: TypeId, nick: &CStr) -> Result<c_int, Error> {
        let v = unsafe { (self.enum_nick)(c"ubeeq-image".as_ptr(), kind(), nick.as_ptr()) };
        if v < 0 {
            return Err("Native image enum is unavailable".into());
        }
        Ok(v)
    }
}
/// Native GObject owns an Arc of the input until its final reference disappears,
/// including references retained by libvips' operation cache. No cached image
/// can observe released Rust input memory.
unsafe extern "C" fn release_source(data: *mut c_void) {
    if !data.is_null() {
        drop(unsafe { Box::<Arc<[u8]>>::from_raw(data.cast()) });
    }
}
#[derive(Clone, Copy)]
pub(super) enum Compression {
    Regular { subsample: bool },
    Publishing { lossless_webp: bool },
}

pub(super) struct Image {
    api: Arc<Api>,
    ptr: NonNull<c_void>,
    source: Arc<[u8]>,
}
impl Drop for Image {
    fn drop(&mut self) {
        unsafe { (self.api.unref)(self.ptr.as_ptr()) };
    }
}
#[derive(Clone, Copy)]
pub(super) enum Preload {
    None,
    Pages(i32),
    Jpeg(i32),
    Scale(f64),
    Svg { density: f64, scale: f64 },
}
impl Vips {
    pub(super) fn open(
        &self,
        source: Arc<[u8]>,
        fail_on: i32,
        preload: Preload,
    ) -> Result<Image, Error> {
        let ptr = if self.loader(&source)? == "jpeg" {
            // Sharp deliberately reloads UHDR as ordinary JPEG, including when
            // the generic native loader would choose a gain-map decoder.
            let mut out = ptr::null_mut();
            let shrink = match preload {
                Preload::Jpeg(v) => v,
                _ => 1,
            };
            self.0.check(unsafe {
                (self.0.jpeg_load)(
                    source.as_ptr().cast(),
                    source.len(),
                    &mut out,
                    c"access".as_ptr(),
                    1 as c_int,
                    c"fail_on".as_ptr(),
                    fail_on,
                    c"shrink".as_ptr(),
                    shrink,
                    ptr::null::<c_char>(),
                )
            })?;
            out
        } else {
            unsafe {
                match preload {
                    Preload::Pages(count) => (self.0.new_buffer)(
                        source.as_ptr().cast(),
                        source.len(),
                        c"".as_ptr(),
                        c"access".as_ptr(),
                        1 as c_int,
                        c"fail_on".as_ptr(),
                        fail_on,
                        c"n".as_ptr(),
                        count as c_int,
                        ptr::null::<c_char>(),
                    ),
                    Preload::None => (self.0.new_buffer)(
                        source.as_ptr().cast(),
                        source.len(),
                        c"".as_ptr(),
                        c"access".as_ptr(),
                        1 as c_int,
                        c"fail_on".as_ptr(),
                        fail_on,
                        ptr::null::<c_char>(),
                    ),
                    Preload::Jpeg(shrink) => (self.0.new_buffer)(
                        source.as_ptr().cast(),
                        source.len(),
                        c"".as_ptr(),
                        c"access".as_ptr(),
                        1 as c_int,
                        c"fail_on".as_ptr(),
                        fail_on,
                        c"shrink".as_ptr(),
                        shrink,
                        ptr::null::<c_char>(),
                    ),
                    Preload::Svg { density, scale } => (self.0.new_buffer)(
                        source.as_ptr().cast(),
                        source.len(),
                        c"".as_ptr(),
                        c"access".as_ptr(),
                        1 as c_int,
                        c"fail_on".as_ptr(),
                        fail_on,
                        c"dpi".as_ptr(),
                        density,
                        c"scale".as_ptr(),
                        scale,
                        c"unlimited".as_ptr(),
                        1 as c_int,
                        ptr::null::<c_char>(),
                    ),
                    Preload::Scale(scale) => (self.0.new_buffer)(
                        source.as_ptr().cast(),
                        source.len(),
                        c"".as_ptr(),
                        c"access".as_ptr(),
                        1 as c_int,
                        c"fail_on".as_ptr(),
                        fail_on,
                        c"scale".as_ptr(),
                        scale,
                        ptr::null::<c_char>(),
                    ),
                }
            }
        };
        let Some(ptr) = NonNull::new(ptr) else {
            self.0.check(-1)?;
            unreachable!()
        };
        let owner = Box::into_raw(Box::new(source.clone()));
        unsafe {
            (self.0.set_data)(
                ptr.as_ptr(),
                c"ubeeq-owned-source".as_ptr(),
                owner.cast(),
                Some(release_source),
            )
        };
        Ok(Image {
            api: self.0.clone(),
            ptr,
            source,
        })
    }
    pub(super) fn loader(&self, source: &[u8]) -> Result<String, Error> {
        let name = unsafe { (self.0.find_loader)(source.as_ptr().cast(), source.len()) };
        if name.is_null() {
            self.0.check(-1)?;
        }
        let name = unsafe { CStr::from_ptr(name) }.to_str()?;
        let format = match name {
            "VipsForeignLoadJpegFile"
            | "VipsForeignLoadJpegBuffer"
            | "VipsForeignLoadUhdr"
            | "VipsForeignLoadUhdrFile"
            | "VipsForeignLoadUhdrBuffer" => "jpeg",
            "VipsForeignLoadPngFile" | "VipsForeignLoadPngBuffer" => "png",
            "VipsForeignLoadWebpFile" | "VipsForeignLoadWebpBuffer" => "webp",
            "VipsForeignLoadTiffFile" | "VipsForeignLoadTiffBuffer" => "tiff",
            "VipsForeignLoadGifFile"
            | "VipsForeignLoadGifBuffer"
            | "VipsForeignLoadNsgifFile"
            | "VipsForeignLoadNsgifBuffer" => "gif",
            "VipsForeignLoadJp2kFile" | "VipsForeignLoadJp2kBuffer" => "jp2",
            "VipsForeignLoadSvgFile" | "VipsForeignLoadSvgBuffer" => "svg",
            "VipsForeignLoadHeifFile" | "VipsForeignLoadHeifBuffer" => "heif",
            "VipsForeignLoadPdfFile" | "VipsForeignLoadPdfBuffer" => "pdf",
            "VipsForeignLoadMagickFile"
            | "VipsForeignLoadMagickBuffer"
            | "VipsForeignLoadMagick7File"
            | "VipsForeignLoadMagick7Buffer" => "magick",
            "VipsForeignLoadOpenslideFile" => "openslide",
            "VipsForeignLoadPpmFile" => "ppm",
            "VipsForeignLoadFitsFile" => "fits",
            "VipsForeignLoadOpenexr" => "exr",
            "VipsForeignLoadJxlFile" | "VipsForeignLoadJxlBuffer" => "jxl",
            "VipsForeignLoadRadFile" | "VipsForeignLoadRadBuffer" => "rad",
            "VipsForeignLoadDcRawFile" | "VipsForeignLoadDcRawBuffer" => "dcraw",
            "VipsForeignLoadVips" | "VipsForeignLoadVipsFile" => "vips",
            "VipsForeignLoadRaw" => "raw",
            _ => return Err("Unsupported image decoder".into()),
        };
        Ok(format.into())
    }
}
pub(super) struct Pixels {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub bands: u32,
}
impl Vips {
    pub(super) fn open_pixels(&self, pixels: Pixels) -> Result<Image, Error> {
        let expected = u64::from(pixels.width)
            .checked_mul(u64::from(pixels.height))
            .and_then(|n| n.checked_mul(u64::from(pixels.bands)))
            .ok_or("Invalid raw image size")?;
        if pixels.width == 0
            || pixels.height == 0
            || pixels.width > i32::MAX as u32
            || pixels.height > i32::MAX as u32
            || !(1..=4).contains(&pixels.bands)
            || expected != pixels.bytes.len() as u64
        {
            return Err("Invalid owned raw image".into());
        }
        let source: Arc<[u8]> = pixels.bytes.into();
        let uchar = self.0.enum_value(self.0.band_type, c"uchar")?;
        let ptr = unsafe {
            (self.0.new_memory)(
                source.as_ptr().cast(),
                source.len(),
                pixels.width as i32,
                pixels.height as i32,
                pixels.bands as i32,
                uchar,
            )
        };
        let Some(ptr) = NonNull::new(ptr) else {
            self.0.check(-1)?;
            unreachable!()
        };
        let owner = Box::into_raw(Box::new(source.clone()));
        unsafe {
            (self.0.set_data)(
                ptr.as_ptr(),
                c"ubeeq-owned-raw".as_ptr(),
                owner.cast(),
                Some(release_source),
            )
        };
        let image = Image {
            api: self.0.clone(),
            ptr,
            source,
        };
        let interpretation = self.0.enum_value(
            self.0.interpretation_type,
            if pixels.bands < 3 { c"b-w" } else { c"srgb" },
        )?;
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.0.copy)(
                image.raw(),
                &mut out,
                c"interpretation".as_ptr(),
                interpretation,
                ptr::null::<c_char>(),
            )
        };
        image.derived(status, out)
    }
}
impl Image {
    pub(super) fn pixels(&self, maximum: usize) -> Result<Pixels, Error> {
        let (width, height) = self.dimensions()?;
        let bands = unsafe { (self.api.bands)(self.raw()) };
        let expected = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|n| n.checked_mul(bands as u64))
            .filter(|n| *n <= maximum as u64)
            .ok_or("Raw image exceeds allocation budget")?;
        if !(1..=4).contains(&bands) {
            return Err("Unsupported raw image channels".into());
        }
        let uchar = self.api.enum_value(self.api.band_type, c"uchar")?;
        let image = self.with_int(self.api.cast, uchar)?;
        let mut length = 0;
        let buffer = unsafe { (self.api.write_memory)(image.raw(), &mut length) };
        if buffer.is_null() {
            self.api.check(-1)?;
            return Err("Missing raw image pixels".into());
        }
        let result = if length as u64 != expected {
            Err("Raw image dimensions changed".into())
        } else {
            Ok(Pixels {
                bytes: unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), length) }.to_vec(),
                width,
                height,
                bands: bands as u32,
            })
        };
        unsafe { (self.api.free)(buffer) };
        result
    }
    pub(super) fn grey(&self) -> Result<Self, Error> {
        self.with_int(
            self.api.colourspace,
            self.api.enum_value(self.api.interpretation_type, c"b-w")?,
        )
    }
    pub(super) fn first_band(&self) -> Result<Self, Error> {
        self.with_int(self.api.extract_band, 0)
    }
    pub(super) fn has_alpha(&self) -> bool {
        unsafe { (self.api.has_alpha)(self.raw()) != 0 }
    }
    /// Pad an opaque, sRGB image to a previously budgeted canvas. If an
    /// odd pixel remains, place it on the right or the bottom.
    pub(super) fn centered(self, width: u32, height: u32, rgb: [u8; 3]) -> Result<Self, Error> {
        let (w, h) = self.dimensions()?;
        if w > width || h > height || width.max(height) > c_int::MAX as u32 {
            return Err("Invalid padding dimensions or bands".into());
        }
        if (w, h) == (width, height) {
            return Ok(self);
        }
        let extend = self.api.enum_value(self.api.extend_type, c"background")?;
        // The sRGB image has either three channels or an extra alpha
        // channel. Give padding its own opaque alpha without compositing
        // the source's transparent pixels.
        let values = [rgb[0], rgb[1], rgb[2], 255].map(f64::from);
        let count = if self.has_alpha() { 4 } else { 3 };
        // As for flatten_rgb, the array owns a copy. vips_embed and
        // vips_extract_area have the same fixed arguments before varargs.
        let array = NonNull::new(unsafe { (self.api.double_array)(values.as_ptr(), count) })
            .ok_or("Missing padding colour")?;
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.api.embed)(
                self.raw(),
                &mut out,
                ((width - w) / 2) as c_int,
                ((height - h) / 2) as c_int,
                width as c_int,
                height as c_int,
                c"extend".as_ptr(),
                extend,
                c"background".as_ptr(),
                array.as_ptr(),
                ptr::null::<c_char>(),
            )
        };
        unsafe { (self.api.area_unref)(array.as_ptr()) };
        self.derived(status, out)
    }
    pub(super) fn flatten_rgb(&self, rgb: [u8; 3]) -> Result<Self, Error> {
        let interpretation = unsafe { (self.api.interpretation)(self.raw()) };
        let factor = if interpretation
            == self
                .api
                .enum_value(self.api.interpretation_type, c"rgb16")?
            || interpretation
                == self
                    .api
                    .enum_value(self.api.interpretation_type, c"grey16")?
        {
            256.
        } else {
            1.
        };
        let values = rgb.map(|v| f64::from(v) * factor);
        // libvips copies the three doubles. Release our boxed array reference
        // on both paths before propagating the operation result.
        let array = NonNull::new(unsafe { (self.api.double_array)(values.as_ptr(), 3) })
            .ok_or("Missing native flatten background")?;
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.api.flatten)(
                self.raw(),
                &mut out,
                c"background".as_ptr(),
                array.as_ptr(),
                ptr::null::<c_char>(),
            )
        };
        unsafe { (self.api.area_unref)(array.as_ptr()) };
        self.derived(status, out)
    }
    pub(super) fn ensure_alpha(mut self) -> Result<Self, Error> {
        if unsafe { (self.api.has_alpha)(self.raw()) } == 0 {
            self = self.unary(self.api.add_alpha)?;
        }
        Ok(self)
    }
    pub(super) fn adjusted(&self, gain: f64, offset: f64) -> Result<Self, Error> {
        if !gain.is_finite() || !offset.is_finite() {
            return Err("Invalid image adjustment".into());
        }
        let bands = unsafe { (self.api.bands)(self.raw()) };
        if !(1..=4).contains(&bands) {
            return Err("Unsupported image adjustment channels".into());
        }
        if unsafe { (self.api.has_alpha)(self.raw()) } != 0 {
            // Preserve the original scalar colour path and untouched alpha.
            // Expanding scalar coefficients into RGBA coefficients selects a
            // different native vector path and can change byte quantization.
            let alpha = self.with_int(self.api.extract_band, bands - 1)?;
            let mut colour = ptr::null_mut();
            let status = unsafe {
                (self.api.extract_band)(
                    self.raw(),
                    &mut colour,
                    0 as c_int,
                    c"n".as_ptr(),
                    bands - 1,
                    ptr::null::<c_char>(),
                )
            };
            let colour = self
                .derived(status, colour)?
                .adjusted_scalar(gain, offset)?;
            let mut out = ptr::null_mut();
            let status = unsafe {
                (self.api.join_pair)(colour.raw(), alpha.raw(), &mut out, ptr::null::<c_char>())
            };
            return colour.derived(status, out);
        }
        self.adjusted_scalar(gain, offset)
    }
    fn adjusted_scalar(&self, gain: f64, offset: f64) -> Result<Self, Error> {
        let a = [gain];
        let b = [offset];
        let mut out = ptr::null_mut();
        let interpretation = unsafe { (self.api.interpretation)(self.raw()) };
        let sixteen = interpretation
            == self
                .api
                .enum_value(self.api.interpretation_type, c"rgb16")?
            || interpretation
                == self
                    .api
                    .enum_value(self.api.interpretation_type, c"grey16")?;
        let status = unsafe {
            (self.api.linear)(
                self.raw(),
                &mut out,
                a.as_ptr(),
                b.as_ptr(),
                1 as c_int,
                c"uchar".as_ptr(),
                (!sixteen) as c_int,
                ptr::null::<c_char>(),
            )
        };
        self.derived(status, out)
    }
    pub(super) fn over(&self, overlay: &Self, left: i32, top: i32) -> Result<Self, Error> {
        if !Arc::ptr_eq(&self.api, &overlay.api) {
            return Err("The same reviewed image library is required".into());
        }
        let mut out = ptr::null_mut();
        // VIPS_BLEND_MODE_OVER is part of the stable native blend-mode ABI.
        let status = unsafe {
            (self.api.composite)(
                self.raw(),
                overlay.raw(),
                &mut out,
                2 as c_int,
                c"x".as_ptr(),
                left,
                c"y".as_ptr(),
                top,
                ptr::null::<c_char>(),
            )
        };
        self.derived(status, out)
    }
    pub(super) fn layers(&self, layers: &[(Self, i32, i32)]) -> Result<Self, Error> {
        if layers.is_empty() || layers.len() > 2 {
            return Err("Invalid image composite layer count".into());
        }
        let mut images = vec![self.raw()];
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for (image, x, y) in layers {
            if !Arc::ptr_eq(&self.api, &image.api) {
                return Err("The same reviewed image library is required".into());
            }
            images.push(image.raw());
            xs.push(*x);
            ys.push(*y);
        }
        let x = unsafe { (self.api.int_array)(xs.as_ptr(), xs.len() as i32) };
        let y = unsafe { (self.api.int_array)(ys.as_ptr(), ys.len() as i32) };
        if x.is_null() || y.is_null() {
            unsafe {
                if !x.is_null() {
                    (self.api.area_unref)(x);
                }
                if !y.is_null() {
                    (self.api.area_unref)(y);
                }
            }
            return Err("Missing native image composite offsets".into());
        }
        let modes = vec![2 as c_int; layers.len()];
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.api.composite_many)(
                images.as_ptr(),
                &mut out,
                images.len() as i32,
                modes.as_ptr(),
                c"x".as_ptr(),
                x,
                c"y".as_ptr(),
                y,
                ptr::null::<c_char>(),
            )
        };
        unsafe {
            (self.api.area_unref)(x);
            (self.api.area_unref)(y);
        }
        self.derived(status, out)
    }
    pub(super) fn tiled(&self, width: u32, height: u32) -> Result<Self, Error> {
        let (w, h) = self.dimensions()?;
        let columns = width.div_ceil(w);
        let rows = height.div_ceil(h);
        if columns == 0 || rows == 0 || columns > i32::MAX as u32 || rows > i32::MAX as u32 {
            return Err("Invalid image tile dimensions".into());
        }
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.api.replicate)(
                self.raw(),
                &mut out,
                columns as i32,
                rows as i32,
                ptr::null::<c_char>(),
            )
        };
        self.derived(status, out)?.extract(0, 0, width, height)
    }
    pub(super) fn png(&self, maximum: usize) -> Result<Vec<u8>, Error> {
        self.png_compressed(maximum, 6)
    }
    pub(super) fn png_compressed(&self, maximum: usize, level: u8) -> Result<Vec<u8>, Error> {
        self.png_filtered(maximum, level, false)
    }
    pub(super) fn png_filtered(
        &self,
        maximum: usize,
        level: u8,
        adaptive: bool,
    ) -> Result<Vec<u8>, Error> {
        self.png_candidate(maximum, level, adaptive)?
            .ok_or_else(|| "Image output exceeds byte budget".into())
    }
    fn png_candidate(
        &self,
        maximum: usize,
        level: u8,
        adaptive: bool,
    ) -> Result<Option<Vec<u8>>, Error> {
        let mut buffer = ptr::null_mut();
        let mut length = 0;
        let status = unsafe {
            (self.api.png)(
                self.raw(),
                &mut buffer,
                &mut length,
                c"keep".as_ptr(),
                0 as c_int,
                c"interlace".as_ptr(),
                0 as c_int,
                c"compression".as_ptr(),
                level as c_int,
                c"filter".as_ptr(),
                // libpng NONE, or ALL_FILTERS for adaptive scanline selection.
                if adaptive { 0xf8 as c_int } else { 8 as c_int },
                c"palette".as_ptr(),
                0 as c_int,
                c"bitdepth".as_ptr(),
                8 as c_int,
                ptr::null::<c_char>(),
            )
        };
        self.encoded(status, buffer, length, maximum)
    }
}

impl Image {
    fn raw(&self) -> ImagePtr {
        self.ptr.as_ptr()
    }
    pub(super) fn encode_raster(
        &self,
        format: super::raster::Format,
        quality: u8,
        maximum: usize,
    ) -> Result<Vec<u8>, Error> {
        self.encode_with_subsampling(format, quality, maximum, true)
    }
    pub(super) fn encode_with_subsampling(
        &self,
        format: super::raster::Format,
        quality: u8,
        maximum: usize,
        subsample: bool,
    ) -> Result<Vec<u8>, Error> {
        self.candidate(format, quality, maximum, Compression::Regular { subsample })?
            .ok_or_else(|| "Image output exceeds byte budget".into())
    }

    /// An oversize encode can be retried at a different quality. Native
    /// failures and invalid inputs must stop the search immediately.
    pub(super) fn candidate(
        &self,
        format: super::raster::Format,
        quality: u8,
        maximum: usize,
        settings: Compression,
    ) -> Result<Option<Vec<u8>>, Error> {
        use super::raster::Format;
        let (subsample, optimized, lossless) = match settings {
            Compression::Regular { subsample } => (subsample, false, false),
            Compression::Publishing { lossless_webp } => (true, true, lossless_webp),
        };
        if matches!(format, Format::Png) {
            return self.png_candidate(maximum, if optimized { 9 } else { 6 }, false);
        }
        let mut buffer = ptr::null_mut();
        let mut length = 0;
        let status = match format {
            Format::Jpeg => unsafe {
                (self.api.jpeg)(
                    self.raw(),
                    &mut buffer,
                    &mut length,
                    c"keep".as_ptr(),
                    0 as c_int,
                    c"Q".as_ptr(),
                    quality as c_int,
                    c"interlace".as_ptr(),
                    optimized as c_int,
                    c"subsample_mode".as_ptr(),
                    if subsample { 1 as c_int } else { 2 as c_int },
                    c"trellis_quant".as_ptr(),
                    optimized as c_int,
                    c"quant_table".as_ptr(),
                    if optimized { 3 as c_int } else { 0 as c_int },
                    c"overshoot_deringing".as_ptr(),
                    optimized as c_int,
                    c"optimize_scans".as_ptr(),
                    optimized as c_int,
                    c"optimize_coding".as_ptr(),
                    1 as c_int,
                    ptr::null::<c_char>(),
                )
            },
            Format::Webp => unsafe {
                (self.api.webp.ok_or("Native WebP encoding is unavailable")?)(
                    self.raw(),
                    &mut buffer,
                    &mut length,
                    c"keep".as_ptr(),
                    0 as c_int,
                    c"Q".as_ptr(),
                    quality as c_int,
                    c"lossless".as_ptr(),
                    lossless as c_int,
                    c"near_lossless".as_ptr(),
                    0 as c_int,
                    c"smart_subsample".as_ptr(),
                    0 as c_int,
                    c"smart_deblock".as_ptr(),
                    0 as c_int,
                    c"preset".as_ptr(),
                    0 as c_int,
                    c"effort".as_ptr(),
                    4 as c_int,
                    c"min_size".as_ptr(),
                    0 as c_int,
                    c"mixed".as_ptr(),
                    0 as c_int,
                    c"exact".as_ptr(),
                    0 as c_int,
                    c"alpha_q".as_ptr(),
                    100 as c_int,
                    ptr::null::<c_char>(),
                )
            },
            Format::Png => unreachable!(),
        };
        self.encoded(status, buffer, length, maximum)
    }
    fn encoded(
        &self,
        status: c_int,
        buffer: *mut c_void,
        length: usize,
        maximum: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        // Always release an allocated buffer, including failure paths.
        let result = self.api.check(status).and_then(|()| {
            if buffer.is_null() {
                return Err("Missing encoded image buffer".into());
            }
            if length > maximum {
                return Ok(None);
            }
            Ok(Some(
                unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), length) }.to_vec(),
            ))
        });
        if !buffer.is_null() {
            unsafe { (self.api.free)(buffer) };
        }
        result
    }
    pub(super) fn dimensions(&self) -> Result<(u32, u32), Error> {
        let w = unsafe { (self.api.width)(self.raw()) };
        let h = unsafe { (self.api.height)(self.raw()) };
        if w < 1 || h < 1 {
            return Err("Image decoder did not produce valid dimensions".into());
        }
        Ok((w as u32, h as u32))
    }
    fn has_field(&self, key: &CStr) -> bool {
        unsafe { (self.api.field_type)(self.raw(), key.as_ptr()) != 0 }
    }
    pub(super) fn pages(&self) -> Result<u32, Error> {
        if !self.has_field(c"n-pages") {
            return Ok(1);
        }
        let mut out = 0;
        self.api
            .check(unsafe { (self.api.field)(self.raw(), c"n-pages".as_ptr(), &mut out) })?;
        if out < 1 {
            return Err("Invalid image page count".into());
        }
        Ok(out as u32)
    }

    pub(super) fn orientation(&self) -> Result<i32, Error> {
        if !self.has_field(c"orientation") {
            return Ok(1);
        }
        let mut out = 0;
        self.api
            .check(unsafe { (self.api.field)(self.raw(), c"orientation".as_ptr(), &mut out) })?;
        Ok(if out == 0 { 1 } else { out })
    }
    fn derived(&self, status: i32, out: ImagePtr) -> Result<Self, Error> {
        self.api.check(status)?;
        Ok(Self {
            api: self.api.clone(),
            ptr: NonNull::new(out).ok_or("Missing native image result")?,
            source: self.source.clone(),
        })
    }
    fn unary(&self, operation: Unary) -> Result<Self, Error> {
        let mut out = ptr::null_mut();
        let status = unsafe { operation(self.raw(), &mut out, ptr::null::<c_char>()) };
        self.derived(status, out)
    }
    fn with_int(&self, operation: WithInt, value: i32) -> Result<Self, Error> {
        let mut out = ptr::null_mut();
        let status = unsafe { operation(self.raw(), &mut out, value, ptr::null::<c_char>()) };
        self.derived(status, out)
    }
    pub(super) fn extract(&self, x: u32, y: u32, w: u32, h: u32) -> Result<Self, Error> {
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.api.extract)(
                self.raw(),
                &mut out,
                x as i32,
                y as i32,
                w as i32,
                h as i32,
                ptr::null::<c_char>(),
            )
        };
        self.derived(status, out)
    }
    fn resized(&self, scale: f64, vscale: f64) -> Result<Self, Error> {
        let kernel = self.api.enum_value(self.api.kernel_type, c"lanczos3")?;
        let mut out = ptr::null_mut();
        let status = unsafe {
            (self.api.resize)(
                self.raw(),
                &mut out,
                scale,
                c"vscale".as_ptr(),
                vscale,
                c"kernel".as_ptr(),
                kernel,
                ptr::null::<c_char>(),
            )
        };
        self.derived(status, out)
    }
    fn colourspace(&self) -> Result<Self, Error> {
        let srgb = self.api.enum_value(self.api.interpretation_type, c"srgb")?;
        self.with_int(self.api.colourspace, srgb)
    }
    fn icc(&self, profile: &CStr, embedded: bool, depth: i32) -> Result<Self, Error> {
        let mut out = ptr::null_mut();
        let status = unsafe {
            if embedded {
                (self.api.icc)(
                    self.raw(),
                    &mut out,
                    profile.as_ptr(),
                    c"embedded".as_ptr(),
                    1 as c_int,
                    c"depth".as_ptr(),
                    depth,
                    c"intent".as_ptr(),
                    0 as c_int,
                    ptr::null::<c_char>(),
                )
            } else {
                (self.api.icc)(
                    self.raw(),
                    &mut out,
                    profile.as_ptr(),
                    c"input_profile".as_ptr(),
                    c"cmyk".as_ptr(),
                    c"intent".as_ptr(),
                    0 as c_int,
                    ptr::null::<c_char>(),
                )
            }
        };
        self.derived(status, out)
    }
    pub(super) fn jpeg(&self, quality: u8, max: usize) -> Result<Vec<u8>, Error> {
        let mut buffer = ptr::null_mut();
        let mut len = 0;
        let status = unsafe {
            (self.api.jpeg)(
                self.raw(),
                &mut buffer,
                &mut len,
                c"keep".as_ptr(),
                0 as c_int,
                c"Q".as_ptr(),
                quality as c_int,
                c"interlace".as_ptr(),
                1 as c_int,
                c"subsample_mode".as_ptr(),
                1 as c_int,
                c"trellis_quant".as_ptr(),
                1 as c_int,
                c"quant_table".as_ptr(),
                3 as c_int,
                c"overshoot_deringing".as_ptr(),
                1 as c_int,
                c"optimize_scans".as_ptr(),
                1 as c_int,
                c"optimize_coding".as_ptr(),
                1 as c_int,
                ptr::null::<c_char>(),
            )
        };
        self.api.check(status)?;
        if buffer.is_null() {
            return Err("Missing encoded image buffer".into());
        }
        let result = if len > max {
            Err("Image renditions exceed output byte budget".into())
        } else {
            Ok(unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), len) }.to_vec())
        };
        unsafe { (self.api.free)(buffer) };
        result
    }
    pub(super) fn oriented(&self) -> Result<Self, Error> {
        // A vertical flip or rotation needs rows outside a sequential
        // decoder's window. Materialize at this point so any decoder shrink
        // and bounded resize have already taken effect. Horizontal reflection
        // alone (EXIF 2) can still consume rows in order.
        if matches!(self.orientation()?, 3..=8) {
            // SAFETY: self owns a live VipsImage. On success libvips transfers
            // one reference even when it can reuse an existing memory image.
            // derived adopts that reference and Drop releases it.
            let out = unsafe { (self.api.copy_memory)(self.raw()) };
            let image = self.derived(if out.is_null() { -1 } else { 0 }, out)?;
            image.unary(self.api.autorot)
        } else {
            self.unary(self.api.autorot)
        }
    }
    pub(super) fn prepare_colour(mut self) -> Result<Self, Error> {
        let interpretation = unsafe { (self.api.interpretation)(self.raw()) };
        let rgb16 = self
            .api
            .enum_value(self.api.interpretation_type, c"rgb16")?;
        let grey16 = self
            .api
            .enum_value(self.api.interpretation_type, c"grey16")?;
        let labs = self.api.enum_value(self.api.interpretation_type, c"labs")?;
        let cmyk = self.api.enum_value(self.api.interpretation_type, c"cmyk")?;
        if self.has_field(c"icc-profile-data") && interpretation != labs && interpretation != grey16
        {
            // Match the retained decoder's recoverable invalid-profile behavior.
            match self.icc(
                if interpretation == rgb16 {
                    c"p3"
                } else {
                    c"srgb"
                },
                true,
                if interpretation == rgb16 { 16 } else { 8 },
            ) {
                Ok(v) => self = v,
                Err(_) => unsafe { (self.api.clear)() },
            }
        } else if interpretation == cmyk {
            self = self.icc(c"srgb", false, 8)?;
        }
        Ok(self)
    }
    pub(super) fn resample(self, hshrink: f64, vshrink: f64) -> Result<Self, Error> {
        self.resample_filtered(hshrink, vshrink, false, 0.)
    }

    /// Keep premultiplied alpha through both filtering operations. Dividing
    /// between resize and blur introduces rounding differences at edges.
    pub(super) fn resample_filtered(
        mut self,
        hshrink: f64,
        vshrink: f64,
        orient: bool,
        blur: f64,
    ) -> Result<Self, Error> {
        let resize = hshrink != 1. || vshrink != 1.;
        let alpha = unsafe { (self.api.has_alpha)(self.raw()) != 0 } && (resize || blur > 0.);
        let format = unsafe { (self.api.format)(self.raw()) };
        if alpha {
            self = self
                .unary(self.api.premultiply)?
                .with_int(self.api.cast, format)?;
        }
        if resize {
            self = self.resized(1. / hshrink, 1. / vshrink)?;
        }
        if orient {
            self = self.oriented()?;
        }
        if blur > 0. {
            let precision = self.api.enum_value(self.api.precision_type, c"integer")?;
            let mut out = ptr::null_mut();
            // libvips gaussblur takes the input, output pointer and sigma,
            // followed by optional named precision (enum) and amplitude (double).
            let status = unsafe {
                (self.api.gaussblur)(
                    self.raw(),
                    &mut out,
                    blur.max(0.3),
                    c"precision".as_ptr(),
                    precision,
                    c"min_ampl".as_ptr(),
                    0.2_f64,
                    ptr::null::<c_char>(),
                )
            };
            self = self.derived(status, out)?;
        }
        if alpha {
            self = self
                .unary(self.api.unpremultiply)?
                .with_int(self.api.cast, format)?;
        }
        Ok(self)
    }
    pub(super) fn output_srgb(mut self) -> Result<Self, Error> {
        let interpretation = unsafe { (self.api.interpretation)(self.raw()) };
        let rgb16 = self
            .api
            .enum_value(self.api.interpretation_type, c"rgb16")?;
        let grey16 = self
            .api
            .enum_value(self.api.interpretation_type, c"grey16")?;
        if interpretation == rgb16 || interpretation == grey16 {
            let ushort = self.api.enum_value(self.api.band_type, c"ushort")?;
            self = self.with_int(self.api.cast, ushort)?;
        }
        self.colourspace()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unpatched_and_ambiguous_reviewed_builds_before_load() {
        for (version, rsvg) in [
            ("8.18.2", [2, 63, 2]),
            ("9.0.0", [2, 63, 2]),
            ("8.18.7.0", [2, 63, 2]),
            ("8.18", [2, 63, 2]),
            ("8.18.7", [2, 63, 1]),
        ] {
            assert!(
                ReviewedBuild {
                    vips_version: version.into(),
                    rsvg_version: rsvg,
                    sha256: [0; 32]
                }
                .validate()
                .is_err()
            );
        }
    }
    #[test]
    fn digest_is_checked_before_executing_native_code() {
        // The current executable is a regular file, but cannot match this digest.
        let build = ReviewedBuild {
            vips_version: "8.18.7".into(),
            rsvg_version: [2, 63, 2],
            sha256: [0; 32],
        };
        let error = unsafe { Vips::load(&std::env::current_exe().unwrap(), build) }
            .err()
            .unwrap();
        assert!(error.to_string().contains("reviewed digest"));
    }
}
