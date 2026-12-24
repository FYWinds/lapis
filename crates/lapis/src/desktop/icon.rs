//! `HICON` icons for the tray, the windows and the taskbar.

use lapis_ui::{LogoPaint, LogoPicture};
use windows::{
    Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
            DeleteObject,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateIconIndirect, DestroyIcon, HICON, ICONINFO, IMAGE_ICON, LoadImageW,
        },
    },
    core::{PCWSTR, Result},
};

/// An owned square icon, destroyed on drop.
pub struct Icon(HICON);

impl Icon {
    /// The logo. Falls back to the default icon embedded in the program if it
    /// cannot be created.
    pub fn of_logo(paint: LogoPaint, side: i32) -> Result<Self> {
        LogoPicture::new(paint, side.unsigned_abs())
            .and_then(|picture| Self::new(side, picture.bgra()).ok())
            .map_or_else(|| Self::of_program(side), Ok)
    }

    fn of_program(side: i32) -> Result<Self> {
        /// The resource ID assigned by the build script.
        const NUMBER: PCWSTR = PCWSTR(1 as _);
        unsafe {
            let program = GetModuleHandleW(None)?.into();
            let icon = LoadImageW(
                Some(program),
                NUMBER,
                IMAGE_ICON,
                side,
                side,
                Default::default(),
            )?;
            Ok(Self(HICON(icon.0)))
        }
    }

    /// Creates a square icon from BGRA pixels, row by row.
    pub fn new(size: i32, picture: impl Iterator<Item = [u8; 4]>) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let pixels =
                std::slice::from_raw_parts_mut(bits.cast::<[u8; 4]>(), (size * size) as usize);
            for (pixel, wanted) in pixels.iter_mut().zip(picture) {
                *pixel = wanted;
            }
            let mask = CreateBitmap(size, size, 1, 1, None);
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                hbmMask: mask,
                hbmColor: color,
                ..Default::default()
            });
            _ = DeleteObject(mask.into());
            _ = DeleteObject(color.into());
            icon.map(Self)
        }
    }

    pub fn handle(&self) -> HICON {
        self.0
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        _ = unsafe { DestroyIcon(self.0) };
    }
}
