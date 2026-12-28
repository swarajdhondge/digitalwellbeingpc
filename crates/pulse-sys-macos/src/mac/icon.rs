//! The icon of an app (`SystemPart::app_icon`): the icon that macOS shows for the app's `.app` bundle (`NSWorkspace`), drawn into a
//! 48 by 48 pixel bitmap and written as a PNG, the size the Windows and Linux parts give. Only image bytes leave; never a path.
//! It reads the icon files of the bundle, so the helper asks once for each app (`send_icon`).

use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{
    NSBitmapImageRep, NSBitmapImageFileType, NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext, NSWorkspace,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use pulse_sys::AppIcon;

/// Pixels on each side, as the Windows part (`SIZE` in `win/icon.rs`).
const SIZE: isize = 48;

/// The icon of the app: from the bundle path when the helper has it, else from the bundle id (the app key is the lower case bundle id).
pub(crate) fn app_icon(key: &str, path: Option<&str>) -> Option<AppIcon> {
    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let bundle_path: String = match path.filter(|p| !p.is_empty()) {
            Some(p) => p.to_string(),
            None => {
                let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(key))?;
                url.path()?.to_string()
            }
        };
        let image = workspace.iconForFile(&NSString::from_str(&bundle_path));
        // SAFETY: no pixel planes are given (null), so the bitmap owns its memory; the other arguments are plain numbers and a color space name.
        let rep: Retained<NSBitmapImageRep> = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                SIZE,
                SIZE,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                0,
                0,
            )
        }?;
        let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        let area = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(SIZE as f64, SIZE as f64));
        image.drawInRect_fromRect_operation_fraction(area, NSRect::ZERO, NSCompositingOperation::SourceOver, 1.0);
        NSGraphicsContext::restoreGraphicsState_class();
        // SAFETY: the properties are an empty dictionary.
        let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
        Some(AppIcon { mime: "image/png", data: data.to_vec() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finder is on every Mac: its bundle gives a PNG of 48 by 48 pixels.
    #[test]
    fn the_icon_of_finder_is_a_png() {
        let icon = app_icon("com.apple.finder", None).expect("an icon for Finder");
        assert_eq!(icon.mime, "image/png");
        assert_eq!(&icon.data[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert_eq!(&icon.data[16..20], &48u32.to_be_bytes());
        assert_eq!(&icon.data[20..24], &48u32.to_be_bytes());
    }

    #[test]
    fn an_unknown_app_has_no_icon() {
        assert!(app_icon("com.example.not-installed-anywhere", None).is_none());
    }
}
