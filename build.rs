//! Windows resources for Birch Hub. No image tools or source-tree outputs.

use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let icon = out.join("birch-hub.ico");
    std::fs::write(&icon, windows_icon()).expect("cannot write Birch Hub icon");

    let version = env!("CARGO_PKG_VERSION");
    let name = env!("CARGO_PKG_NAME");
    let license = env!("CARGO_PKG_LICENSE");
    let [major, minor, patch] = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|part| {
        part.parse::<u16>()
            .expect("Windows version component exceeds 65535")
    });

    // GPUI loads icon resource 1. rc.exe accepts forward slashes in absolute paths.
    let path = icon.display().to_string().replace('\\', "/");
    let path = path.trim_start_matches("//?/");
    let rc = format!(
        r#"1 ICON "{path}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "The Birch Hub Contributors"
      VALUE "FileDescription", "Birch Hub"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "{name}"
      VALUE "LegalCopyright", "{license}"
      VALUE "OriginalFilename", "{name}.exe"
      VALUE "ProductName", "Birch Hub"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let script = out.join("birch-hub.rc");
    std::fs::write(&script, rc).expect("cannot write Windows resource script");
    embed_resource::compile(script, embed_resource::NONE)
        .manifest_optional()
        .expect("cannot compile Windows resources (requires the Windows SDK)");
}

/// An ICO directory followed by one uncompressed 32-bit DIB per size.
fn windows_icon() -> Vec<u8> {
    const SIZES: [usize; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    ico.resize(6 + 16 * SIZES.len(), 0);
    for (index, size) in SIZES.into_iter().enumerate() {
        let offset = ico.len();
        // BITMAPINFOHEADER counts the color and mask rows together.
        ico.extend_from_slice(&40_u32.to_le_bytes());
        ico.extend_from_slice(&(size as u32).to_le_bytes());
        ico.extend_from_slice(&((2 * size) as u32).to_le_bytes());
        ico.extend_from_slice(&[1, 0, 32, 0]);
        ico.extend_from_slice(&[0; 24]);

        // Both planes run bottom-up. AND mask rows are padded to a DWORD.
        let stride = size.div_ceil(32) * 4;
        let mut mask = vec![0_u8; size * stride];
        let center = |i: usize| (i as f32 + 0.5) * 32.0 / size as f32;
        for row in 0..size {
            let y = center(size - row - 1);
            for column in 0..size {
                let pixel = bgra(center(column), y);
                if pixel[3] == 0 {
                    mask[row * stride + column / 8] |= 0x80 >> (column % 8);
                }
                ico.extend_from_slice(&pixel);
            }
        }
        ico.extend_from_slice(&mask);

        let length = ico.len() - offset;
        let start = 6 + 16 * index;
        let entry = &mut ico[start..start + 16];
        // The one-byte ICO dimension uses zero for 256 pixels.
        let dimension = size as u8;
        entry[..8].copy_from_slice(&[dimension, dimension, 0, 0, 1, 0, 32, 0]);
        entry[8..12].copy_from_slice(&(length as u32).to_le_bytes());
        entry[12..].copy_from_slice(&(offset as u32).to_le_bytes());
    }
    ico
}

/// Pixel centers on the 32 px grid from src/tray.rs. Use the Birch palette
/// directly so build dependencies never pull in the UI toolkit.
fn bgra(x: f32, y: f32) -> [u8; 4] {
    let dx = x - x.clamp(7.5, 24.5);
    let dy = y - y.clamp(7.5, 24.5);
    if dx * dx + dy * dy > 52.0 {
        return [0; 4];
    }
    let panel = ((6.0..14.0).contains(&x)
        && ((6.0..18.0).contains(&y) || (20.0..26.0).contains(&y)))
        || ((18.0..26.0).contains(&x) && ((6.0..12.0).contains(&y) || (14.0..26.0).contains(&y)));
    if panel {
        [0xea, 0xf4, 0xf8, 0xff]
    } else {
        [0x49, 0x71, 0x2c, 0xff]
    }
}
