//! Icons for the tray and the taskbar, which want an `HICON`.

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

/// Of a square of pixels, for as long as it is kept.
pub struct Icon(HICON);

impl Icon {
    /// The one of lapis, in the size that is nearest.
    pub fn of_lapis(side: i32) -> Result<Self> {
        /// As the build script has put it into the program.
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

    /// A square icon of BGRA pixels, row by row.
    pub fn new(size: i32, picture: &[[u8; 4]]) -> Result<Self> {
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
                *pixel = *wanted;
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
