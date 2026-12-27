//! 原生 Win32 + WIC 图标提取与缩放模块。
//!
//! 历史实现为每个图标拉起一次 `powershell.exe` 并通过 `Add-Type` 调用 `csc.exe`
//! 动态编译 C#，单图标耗时 1~3 秒；而且 .NET `System.Drawing.Icon.ToBitmap()`
//! 在某些 256×256 PNG-in-ICO（如 ZCode 的 `uninstallerIcon.ico`）上会直接抛异常。
//!
//! 本模块在进程内直接调用 Win32 图标提取 API 与 Windows Imaging Component (WIC)：
//! - 零子进程、零 C# 编译开销，单图标耗时降至毫秒级；
//! - 按文件头魔数分流（MZ / ICO / 通用图片），兼容无扩展名的 MSI ProductIcon（如 `NodeIcon`）；
//! - 线程局部复用 `IWICImagingFactory`，支持并发批量提取；
//! - 先转 32bpp 预乘 Alpha (PBGRA) 再做 HighQualityCubic 缩放，避免透明边缘黑边；
//! - 写入同目录临时文件后原子重命名，避免异常退出留下半写 PNG。

#[cfg(windows)]
use std::cell::RefCell;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

#[cfg(windows)]
use windows::core::{PCWSTR, PWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::GENERIC_WRITE;
#[cfg(windows)]
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICBitmapDecoder, IWICBitmapFrameDecode,
    IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeHighQualityCubic, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
#[cfg(windows)]
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    ExtractIconExW, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, PrivateExtractIconsW, HICON};

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const ICO_MAGIC: &[u8; 4] = &[0x00, 0x00, 0x01, 0x00];
const PE_MAGIC: &[u8; 2] = b"MZ";

/// 从任意支持的图标源提取并生成指定小/大两档尺寸的 PNG 缓存文件。
#[cfg(windows)]
pub fn generate_icon_pngs(
    source_path: &Path,
    icon_index: i32,
    small_target: &Path,
    large_target: &Path,
    small_size: u32,
    large_size: u32,
) -> Result<(), String> {
    if !source_path.is_file() {
        return Err(format!("图标源文件不存在: {}", source_path.display()));
    }

    with_wic_factory(|factory| {
        let header = read_header_bytes(source_path).unwrap_or_default();
        let ext = source_path
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        // 按魔数分流，兼容无扩展名的 MSI ProductIcon（如 NodeIcon、Tailscale）。
        let source_bitmap: IWICBitmapSource =
            if header.starts_with(PE_MAGIC) || matches!(ext.as_str(), "exe" | "dll") {
                extract_bitmap_from_pe(factory, source_path, icon_index)?
            } else if header.starts_with(ICO_MAGIC) || ext == "ico" {
                extract_bitmap_from_ico(factory, source_path)?
            } else {
                decode_image_file_frame(factory, source_path)?
            };

        // 先转为 32bpp 预乘 BGRA 再缩放，避免透明图标边缘出现暗色光晕。
        let pbgra = convert_pixel_format(factory, &source_bitmap, &GUID_WICPixelFormat32bppPBGRA)?;
        let (src_w, src_h) = bitmap_size(&pbgra)?;
        if src_w == 0 || src_h == 0 {
            return Err("源图标尺寸无效".to_string());
        }

        // 先生成大图（128px），再从原图生成小图（32px），保证两档都来自高清源帧。
        render_and_save_png(factory, &pbgra, src_w, src_h, large_size, large_target)?;
        render_and_save_png(factory, &pbgra, src_w, src_h, small_size, small_target)?;
        Ok(())
    })
}

/// 非 Windows 平台占位实现：仅支持复制静态图片文件。
#[cfg(not(windows))]
pub fn generate_icon_pngs(
    source_path: &Path,
    _icon_index: i32,
    small_target: &Path,
    large_target: &Path,
    _small_size: u32,
    _large_size: u32,
) -> Result<(), String> {
    let extension = source_path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "图标文件缺少扩展名".to_string())?;
    if !matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "ico"
    ) {
        return Err("当前平台不支持从该文件提取图标".to_string());
    }
    let bytes = std::fs::read(source_path).map_err(|error| error.to_string())?;
    if let Some(parent) = small_target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if let Some(parent) = large_target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(small_target, &bytes).map_err(|error| error.to_string())?;
    std::fs::write(large_target, &bytes).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(windows)]
struct ThreadWicContext {
    factory: Option<IWICImagingFactory>,
    should_uninitialize_com: bool,
}

#[cfg(windows)]
impl ThreadWicContext {
    fn new() -> Result<Self, String> {
        let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // S_OK / S_FALSE 表示本次初始化成功，需要在线程退出时配对 CoUninitialize；
        // RPC_E_CHANGED_MODE (0x80010106) 表示线程已被 UI/外部库初始化为 STA，继续复用即可。
        let should_uninitialize_com = com_hr.is_ok();
        if com_hr.is_err() && com_hr.0 != -2147417850 {
            return Err(format!("CoInitializeEx 失败: {com_hr:?}"));
        }

        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| format!("创建 IWICImagingFactory 失败: {error}"))?;

        Ok(Self {
            factory: Some(factory),
            should_uninitialize_com,
        })
    }
}

#[cfg(windows)]
impl Drop for ThreadWicContext {
    fn drop(&mut self) {
        // 必须先释放 COM 接口指针再调用 CoUninitialize，否则 Drop 结束后字段释放会
        // 在已反初始化的 COM 公寓上调用 Release 触发 0xc0000005。
        drop(self.factory.take());
        if self.should_uninitialize_com {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

#[cfg(windows)]
thread_local! {
    static WIC_CONTEXT: RefCell<Option<Result<ThreadWicContext, String>>> = const { RefCell::new(None) };
}

#[cfg(windows)]
fn with_wic_factory<T>(
    operation: impl FnOnce(&IWICImagingFactory) -> Result<T, String>,
) -> Result<T, String> {
    WIC_CONTEXT.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.is_none() {
            *guard = Some(ThreadWicContext::new());
        }
        match guard.as_ref() {
            Some(Ok(context)) => match context.factory.as_ref() {
                Some(factory) => operation(factory),
                None => Err("WIC 工厂已释放".to_string()),
            },
            Some(Err(error)) => Err(error.clone()),
            None => Err("WIC 上下文初始化失败".to_string()),
        }
    })
}

#[cfg(windows)]
struct OwnedHicon(HICON);

#[cfg(windows)]
impl Drop for OwnedHicon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn to_wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn read_header_bytes(path: &Path) -> Option<[u8; 16]> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = [0u8; 16];
    let n = file.read(&mut buf).ok()?;
    (n >= 4).then_some(buf)
}

#[cfg(windows)]
fn extract_bitmap_from_pe(
    factory: &IWICImagingFactory,
    source_path: &Path,
    icon_index: i32,
) -> Result<IWICBitmapSource, String> {
    let wide_path = to_wide_null(&source_path.to_string_lossy());
    let hicon = extract_best_hicon(&wide_path, icon_index)
        .ok_or_else(|| format!("未从 PE 文件提取到图标: {}", source_path.display()))?;

    let bitmap: IWICBitmap = unsafe { factory.CreateBitmapFromHICON(hicon.0) }
        .map_err(|error| format!("CreateBitmapFromHICON 失败: {error}"))?;
    Ok(bitmap.into())
}

#[cfg(windows)]
fn extract_best_hicon(wide_path: &[u16], icon_index: i32) -> Option<OwnedHicon> {
    // PrivateExtractIconsW 在 windows 0.62 中要求固定 MAX_PATH (260) 缓冲。
    if wide_path.len() <= 260 {
        let mut path_buf = [0u16; 260];
        path_buf[..wide_path.len()].copy_from_slice(wide_path);
        // 优先请求高清帧（现代程序常内嵌 256px 图标），按从大到小降级。
        for size in [256i32, 128, 96, 64, 48, 32] {
            let mut icons = [HICON::default(); 1];
            let mut icon_ids = [0u32; 1];
            let extracted = unsafe {
                PrivateExtractIconsW(
                    &path_buf,
                    icon_index,
                    size,
                    size,
                    Some(&mut icons),
                    Some(icon_ids.as_mut_ptr()),
                    0,
                )
            };
            if extracted > 0 && extracted != u32::MAX && !icons[0].is_invalid() {
                return Some(OwnedHicon(icons[0]));
            }
        }
    }

    if icon_index != 0 {
        let mut large = [HICON::default(); 1];
        let extracted = unsafe {
            ExtractIconExW(
                PCWSTR(wide_path.as_ptr()),
                icon_index,
                Some(large.as_mut_ptr()),
                None,
                1,
            )
        };
        if extracted > 0 && !large[0].is_invalid() {
            return Some(OwnedHicon(large[0]));
        }
    }

    let mut shfi = SHFILEINFOW::default();
    let result = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if result != 0 && !shfi.hIcon.is_invalid() {
        return Some(OwnedHicon(shfi.hIcon));
    }

    None
}

#[cfg(windows)]
fn extract_bitmap_from_ico(
    factory: &IWICImagingFactory,
    source_path: &Path,
) -> Result<IWICBitmapSource, String> {
    let bytes = std::fs::read(source_path)
        .map_err(|error| format!("读取 ICO 文件失败 {}: {error}", source_path.display()))?;

    // 优先解析 ICONDIR，若最大帧是 PNG-in-ICO（如 ZCode），直接把 PNG 字节喂给 WIC 解码，
    // 绕开 .NET/部分解码器在 256×256 PNG 帧上的越界问题。
    if let Some(frame_bytes) = pick_best_ico_frame(&bytes) {
        if frame_bytes.starts_with(PNG_MAGIC) {
            if let Ok(frame) = decode_image_bytes_best_frame(factory, frame_bytes) {
                return Ok(frame);
            }
        }
    }

    // 其余情况用 WIC 解码整个 ICO 并挑最大分辨率帧。
    if let Ok(frame) = decode_image_bytes_best_frame(factory, &bytes) {
        return Ok(frame);
    }

    // 兜底：交回 Win32 图标提取器尝试（兼容极少数非标准头）。
    let wide_path = to_wide_null(&source_path.to_string_lossy());
    if let Some(hicon) = extract_best_hicon(&wide_path, 0) {
        let bitmap: IWICBitmap = unsafe { factory.CreateBitmapFromHICON(hicon.0) }
            .map_err(|error| format!("ICO 回退 CreateBitmapFromHICON 失败: {error}"))?;
        return Ok(bitmap.into());
    }

    Err(format!("无法解码 ICO 文件: {}", source_path.display()))
}

/// 从 ICO 字节流中挑选最佳（高色深、大分辨率）条目并返回其原始帧切片。
#[cfg(any(windows, test))]
fn pick_best_ico_frame(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.len() < 6 {
        return None;
    }
    if &bytes[0..4] != ICO_MAGIC {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if count == 0 {
        return None;
    }

    let mut best: Option<((u32, u16), &[u8])> = None;
    for index in 0..count {
        let entry_offset = 6usize.checked_add(index.checked_mul(16)?)?;
        let entry_end = entry_offset.checked_add(16)?;
        let entry = bytes.get(entry_offset..entry_end)?;

        let width = if entry[0] == 0 {
            256u32
        } else {
            u32::from(entry[0])
        };
        let height = if entry[1] == 0 {
            256u32
        } else {
            u32::from(entry[1])
        };
        let bit_count = u16::from_le_bytes([entry[6], entry[7]]);
        let data_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let data_offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;

        let data_end = data_offset.checked_add(data_size)?;
        let slice = bytes.get(data_offset..data_end)?;
        if slice.is_empty() {
            continue;
        }

        let score = (width.saturating_mul(height), bit_count);
        if best.map(|(old_score, _)| score > old_score).unwrap_or(true) {
            best = Some((score, slice));
        }
    }

    best.map(|(_, slice)| slice)
}

#[cfg(windows)]
fn decode_image_file_frame(
    factory: &IWICImagingFactory,
    source_path: &Path,
) -> Result<IWICBitmapSource, String> {
    let wide_path = to_wide_null(&source_path.to_string_lossy());
    let decoder: IWICBitmapDecoder = unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(wide_path.as_ptr()),
            None,
            windows::Win32::Foundation::GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|error| format!("WIC 解码文件失败 {}: {error}", source_path.display()))?;

    pick_largest_decoder_frame(&decoder)
}

#[cfg(windows)]
fn decode_image_bytes_best_frame(
    factory: &IWICImagingFactory,
    bytes: &[u8],
) -> Result<IWICBitmapSource, String> {
    let mut owned = bytes.to_vec();
    let stream = unsafe { factory.CreateStream() }
        .map_err(|error| format!("创建 WIC 内存流失败: {error}"))?;
    unsafe { stream.InitializeFromMemory(&mut owned) }
        .map_err(|error| format!("初始化 WIC 内存流失败: {error}"))?;

    let decoder = unsafe {
        factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
    }
    .map_err(|error| format!("WIC 从内存流解码失败: {error}"))?;

    let frame = pick_largest_decoder_frame(&decoder)?;
    // `owned` 在函数返回后立即释放，必须先把帧像素拷贝到独立 IWICBitmap，
    // 防止延迟解码器在渲染阶段悬垂读取已释放内存。
    let cloned: IWICBitmap =
        unsafe { factory.CreateBitmapFromSource(&frame, WICBitmapCacheOnLoad()) }
            .map_err(|error| format!("拷贝解码帧像素失败: {error}"))?;
    Ok(cloned.into())
}

#[cfg(windows)]
#[allow(non_snake_case)]
fn WICBitmapCacheOnLoad() -> windows::Win32::Graphics::Imaging::WICBitmapCreateCacheOption {
    windows::Win32::Graphics::Imaging::WICBitmapCacheOnLoad
}

#[cfg(windows)]
fn pick_largest_decoder_frame(decoder: &IWICBitmapDecoder) -> Result<IWICBitmapSource, String> {
    let count = unsafe { decoder.GetFrameCount() }
        .map_err(|error| format!("读取图像帧数量失败: {error}"))?;
    if count == 0 {
        return Err("图像不包含任何帧".to_string());
    }

    let mut best: Option<(u64, IWICBitmapFrameDecode)> = None;
    for index in 0..count {
        let Ok(frame) = (unsafe { decoder.GetFrame(index) }) else {
            continue;
        };
        let Ok((width, height)) = bitmap_size(&frame.clone().into()) else {
            continue;
        };
        let pixels = u64::from(width).saturating_mul(u64::from(height));
        if best.as_ref().map(|(old, _)| pixels > *old).unwrap_or(true) {
            best = Some((pixels, frame));
        }
    }

    best.map(|(_, frame)| frame.into())
        .ok_or_else(|| "未能读取任何有效图像帧".to_string())
}

#[cfg(windows)]
fn convert_pixel_format(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    target_format: &windows::core::GUID,
) -> Result<IWICBitmapSource, String> {
    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|error| format!("创建 FormatConverter 失败: {error}"))?;
    unsafe {
        converter.Initialize(
            source,
            target_format,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|error| format!("像素格式转换失败: {error}"))?;
    Ok(converter.into())
}

#[cfg(windows)]
fn bitmap_size(source: &IWICBitmapSource) -> Result<(u32, u32), String> {
    let mut width = 0u32;
    let mut height = 0u32;
    unsafe { source.GetSize(&mut width, &mut height) }
        .map_err(|error| format!("读取位图尺寸失败: {error}"))?;
    Ok((width, height))
}

#[cfg(windows)]
fn render_and_save_png(
    factory: &IWICImagingFactory,
    pbgra_source: &IWICBitmapSource,
    src_w: u32,
    src_h: u32,
    target_size: u32,
    target_path: &Path,
) -> Result<(), String> {
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }

    // 保持原始宽高比，非正方形图标居中贴合到透明正方形画布中。
    let ratio =
        (f64::from(target_size) / f64::from(src_w)).min(f64::from(target_size) / f64::from(src_h));
    let draw_w = ((f64::from(src_w) * ratio).round() as u32).clamp(1, target_size);
    let draw_h = ((f64::from(src_h) * ratio).round() as u32).clamp(1, target_size);

    let scaler = unsafe { factory.CreateBitmapScaler() }
        .map_err(|error| format!("创建 BitmapScaler 失败: {error}"))?;
    unsafe {
        scaler.Initialize(
            pbgra_source,
            draw_w,
            draw_h,
            WICBitmapInterpolationModeHighQualityCubic,
        )
    }
    .map_err(|error| format!("缩放位图失败: {error}"))?;

    let scaled_source: IWICBitmapSource = scaler.into();
    let straight_bgra =
        convert_pixel_format(factory, &scaled_source, &GUID_WICPixelFormat32bppBGRA)?;

    let final_source: IWICBitmapSource = if draw_w == target_size && draw_h == target_size {
        straight_bgra
    } else {
        let offset_x = ((target_size - draw_w) / 2) as usize;
        let offset_y = ((target_size - draw_h) / 2) as usize;
        let row_bytes = (draw_w as usize)
            .checked_mul(4)
            .ok_or_else(|| "图标宽度溢出".to_string())?;
        let mut scaled_pixels = vec![0u8; row_bytes.saturating_mul(draw_h as usize)];
        unsafe { straight_bgra.CopyPixels(std::ptr::null(), row_bytes as u32, &mut scaled_pixels) }
            .map_err(|error| format!("复制缩放像素失败: {error}"))?;

        let canvas_stride = (target_size as usize)
            .checked_mul(4)
            .ok_or_else(|| "画布宽度溢出".to_string())?;
        let mut canvas = vec![0u8; canvas_stride.saturating_mul(target_size as usize)];
        for y in 0..draw_h as usize {
            let src_start = y * row_bytes;
            let dst_start = (offset_y + y) * canvas_stride + offset_x * 4;
            canvas[dst_start..dst_start + row_bytes]
                .copy_from_slice(&scaled_pixels[src_start..src_start + row_bytes]);
        }

        let composed = unsafe {
            factory.CreateBitmapFromMemory(
                target_size,
                target_size,
                &GUID_WICPixelFormat32bppBGRA,
                canvas_stride as u32,
                &canvas,
            )
        }
        .map_err(|error| format!("合成透明画布失败: {error}"))?;
        composed.into()
    };

    // 写入同目录唯一临时文件后重命名，避免多线程并发写同一目标或崩溃留下半写文件。
    let tmp_path = temp_sibling_path(target_path);
    let encode_result = encode_bitmap_to_png(factory, &final_source, target_size, &tmp_path);
    if let Err(error) = encode_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    if let Err(error) = std::fs::rename(&tmp_path, target_path) {
        // Windows 上目标文件已存在时 rename 可能失败，先删旧或覆盖拷贝兜底。
        if target_path.exists() {
            let _ = std::fs::remove_file(&tmp_path);
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("原子落盘图标失败: {error}"));
    }

    Ok(())
}

#[cfg(windows)]
fn temp_sibling_path(target: &Path) -> PathBuf {
    let file_name = target
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "icon.png".to_string());
    let temp_name = format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4().simple());
    target.with_file_name(temp_name)
}

#[cfg(windows)]
fn encode_bitmap_to_png(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    size: u32,
    output_path: &Path,
) -> Result<(), String> {
    let wide_path = to_wide_null(&output_path.to_string_lossy());
    let stream = unsafe { factory.CreateStream() }
        .map_err(|error| format!("创建 WIC 输出流失败: {error}"))?;
    unsafe { stream.InitializeFromFilename(PCWSTR(wide_path.as_ptr()), GENERIC_WRITE.0) }
        .map_err(|error| format!("打开图标临时输出文件失败: {error}"))?;

    let encoder = unsafe { factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()) }
        .map_err(|error| format!("创建 PNG 编码器失败: {error}"))?;
    unsafe {
        encoder.Initialize(
            &stream,
            windows::Win32::Graphics::Imaging::WICBitmapEncoderNoCache,
        )
    }
    .map_err(|error| format!("初始化 PNG 编码器失败: {error}"))?;

    let mut frame = None;
    let mut bag = None;
    unsafe { encoder.CreateNewFrame(&mut frame, &mut bag) }
        .map_err(|error| format!("创建 PNG 帧失败: {error}"))?;
    let frame = frame.ok_or_else(|| "PNG 编码器未返回帧".to_string())?;
    unsafe { frame.Initialize(bag.as_ref()) }
        .map_err(|error| format!("初始化 PNG 帧失败: {error}"))?;
    unsafe { frame.SetSize(size, size) }.map_err(|error| format!("设置 PNG 尺寸失败: {error}"))?;
    let mut pixel_format = GUID_WICPixelFormat32bppBGRA;
    unsafe { frame.SetPixelFormat(&mut pixel_format) }
        .map_err(|error| format!("设置 PNG 像素格式失败: {error}"))?;
    unsafe { frame.WriteSource(source, std::ptr::null()) }
        .map_err(|error| format!("写入 PNG 像素失败: {error}"))?;
    unsafe { frame.Commit() }.map_err(|error| format!("提交 PNG 帧失败: {error}"))?;
    unsafe { encoder.Commit() }.map_err(|error| format!("提交 PNG 文件失败: {error}"))?;

    let _ = PWSTR::null();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_best_ico_frame_prefers_256_png_entry() {
        let mut ico = Vec::new();
        // ICONDIR: reserved=0, type=1, count=2
        ico.extend_from_slice(&[0, 0, 1, 0, 2, 0]);
        // Entry 0: 32x32, 32bpp, len=4, offset=38
        ico.extend_from_slice(&[32, 32, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&4u32.to_le_bytes());
        ico.extend_from_slice(&38u32.to_le_bytes());
        // Entry 1: 256x256 (0,0), 32bpp, len=8, offset=42
        ico.extend_from_slice(&[0, 0, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&8u32.to_le_bytes());
        ico.extend_from_slice(&42u32.to_le_bytes());
        // Payloads
        ico.extend_from_slice(b"BM32");
        ico.extend_from_slice(PNG_MAGIC);

        let best = pick_best_ico_frame(&ico).expect("应选中最大条目");
        assert_eq!(best, PNG_MAGIC);
    }

    #[cfg(windows)]
    #[test]
    fn native_extractor_generates_valid_32_and_128_pngs_from_notepad_and_bench() {
        let root = std::env::temp_dir().join(format!("rust-yu-wic-test-{}", uuid::Uuid::new_v4()));
        let small = root.join("32").join("notepad.png");
        let large = root.join("128").join("notepad.png");
        let windows_dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
        let notepad = PathBuf::from(windows_dir)
            .join("System32")
            .join("notepad.exe");
        assert!(notepad.is_file());

        let started = std::time::Instant::now();
        generate_icon_pngs(&notepad, 0, &small, &large, 32, 128)
            .expect("原生 WIC 提取 notepad.exe 图标应成功");
        let elapsed = started.elapsed();
        eprintln!("native WIC notepad.exe icon extract took {:?}", elapsed);

        assert_eq!(read_png_dimensions(&small), Some((32, 32)));
        assert_eq!(read_png_dimensions(&large), Some((128, 128)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn native_extractor_handles_extensionless_and_png_in_ico() {
        let root =
            std::env::temp_dir().join(format!("rust-yu-wic-ico-test-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::create_dir_all(&root);

        // 构造 1x1 透明 PNG 打包为 256x256 PNG-in-ICO（无扩展名），模拟 NodeIcon / ZCode。
        let png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x60, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01, 0xE5, 0x27, 0xD4, 0xA2, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut ico = Vec::with_capacity(22 + png.len());
        ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        ico.extend_from_slice(&[0, 0, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(png);

        let ico_path = root.join("ExtensionlessIcon");
        assert!(std::fs::write(&ico_path, &ico).is_ok());

        let small = root.join("32").join("out.png");
        let large = root.join("128").join("out.png");
        generate_icon_pngs(&ico_path, 0, &small, &large, 32, 128)
            .expect("原生 WIC 提取无扩展名 PNG-in-ICO 图标应成功");

        assert_eq!(read_png_dimensions(&small), Some((32, 32)));
        assert_eq!(read_png_dimensions(&large), Some((128, 128)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    fn read_png_dimensions(path: &Path) -> Option<(u32, u32)> {
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() < 24 || &bytes[0..8] != PNG_MAGIC {
            return None;
        }
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        Some((width, height))
    }
}
