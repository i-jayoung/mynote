//! Shared by the two Windows build scripts and the installer packagers.
#[path = "../crates/mynote-app/src/backend/icon_art.rs"]
mod icon_art;
use std::{fs, path::Path};

// alpha < beta < rc < stable, even when Windows compares numeric resources.
pub fn numeric(version: &str) -> [u16; 4] {
    let (base, channel) = version.split_once('-').unwrap_or((version, ""));
    let [major, minor, patch]: [u16; 3] = base
        .split('.')
        .map(|v| v.parse().expect("invalid release version"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("expected x.y.z");
    assert!(
        major < 99 && minor < 100 && patch < 100,
        "macOS build number overflow"
    );
    let rank = if channel.is_empty() {
        99
    } else {
        let (tag, serial) = channel
            .split_once('.')
            .expect("expected alpha.N, beta.N or rc.N");
        let n: u16 = serial.parse().expect("invalid prerelease number");
        assert!((1..=32).contains(&n), "prerelease serial must be 1..32");
        n + match tag {
            "alpha" => 0,
            "beta" => 32,
            "rc" => 64,
            _ => panic!("unknown prerelease"),
        }
    };
    [major, minor, patch, rank]
}

pub fn write_ico(path: &Path) {
    let sizes = [16, 24, 32, 48, 64, 128, 256];
    let mut data = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut pixels = Vec::new();
    for size in sizes {
        let png = icon_art::render_logo_png(size);
        let offset = 6 + 16 * sizes.len() + pixels.len();
        data.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        data.extend((png.len() as u32).to_le_bytes());
        data.extend((offset as u32).to_le_bytes());
        pixels.extend(png);
    }
    data.extend(pixels);
    fs::write(path, data).unwrap();
}

#[allow(dead_code)]
fn main() {
    let mut args = std::env::args().skip(1);
    let version = args.next().expect("missing cargo version");
    let [major, minor, patch, rank] = numeric(&version);
    let dir = args.next().expect("missing asset directory");
    let out = Path::new(&dir);
    fs::create_dir_all(out).unwrap();
    if cfg!(target_os = "macos") {
        for size in [16, 32, 128, 256, 512] {
            for (scale, suffix) in [(1, ""), (2, "@2x")] {
                fs::write(
                    out.join(format!("icon_{size}x{size}{suffix}.png")),
                    icon_art::render_logo_png(size * scale),
                )
                .unwrap();
            }
        }
        println!("{}.{}.{}", 1 + major * 100 + minor, patch, rank);
    } else {
        write_ico(&out.join("MyNote.ico"));
        println!("{major}.{minor}.{patch}.{rank}");
    }
}

#[test]
fn releases_sort_numerically() {
    let versions = [
        "0.3.0-alpha.3",
        "0.3.0-alpha.4",
        "0.3.0-alpha.32",
        "0.3.0-beta.1",
        "0.3.0-rc.1",
        "0.3.0",
        "0.3.1-alpha.1",
        "0.4.0",
        "1.0.0",
    ]
    .map(numeric);
    assert!(versions.windows(2).all(|w| w[0] < w[1]));
}
