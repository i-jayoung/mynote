// The public download route can never look up arbitrary objects or use the sync buckets.
pub(super) fn allowed(path: &str) -> bool {
    if path == "latest.json" {
        return true;
    }
    let Some((version, file)) = path.split_once('/') else {
        return false;
    };
    let mut parts = version.split('.');
    for limit in [98, 99, 99] {
        let Some(s) = parts.next() else { return false };
        if !s
            .parse::<u8>()
            .is_ok_and(|n| n <= limit && n.to_string() == s)
        {
            return false;
        }
    }
    parts.next().is_none()
        && [
            "windows-x64-Setup.exe",
            "windows-arm64-Setup.exe",
            "windows-arm64-portable.zip",
            "windows-x64-portable.zip",
            "macos-arm64-portable.zip",
            "macos-x86_64-portable.zip",
            "macos-arm64.pkg",
            "macos-x86_64.pkg",
        ]
        .iter()
        .any(|suffix| file == format!("MyNote-{version}-{suffix}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_version_matched_desktop_artifacts_are_public() {
        for path in [
            "latest.json",
            "1.2.3/MyNote-1.2.3-windows-x64-Setup.exe",
            "0.4.4/MyNote-0.4.4-windows-arm64-Setup.exe",
            "0.4.4/MyNote-0.4.4-windows-x64-portable.zip",
            "0.4.4/MyNote-0.4.4-windows-arm64-portable.zip",
            "0.4.4/MyNote-0.4.4-macos-arm64-portable.zip",
            "0.4.4/MyNote-0.4.4-macos-x86_64-portable.zip",
            "0.3.10/MyNote-0.3.10-macos-arm64.pkg",
            "0.3.10/MyNote-0.3.10-macos-x86_64.pkg",
        ] {
            assert!(super::allowed(path));
        }
        for path in [
            "",
            "../sync",
            "1.2.3/manifest.json",
            "0.4.4/MyNote-0.4.4-windows-arm64-portable.exe",
            "0.4.4/MyNote-0.4.4-windows-arm64-portable.zip/other",
            "1.2.3/MyNote-1.2.4-macos-arm64.pkg",
            "1.2.3/MyNote-1.2.3-macos-arm64.pkg/other",
            "latest.json.bak",
        ] {
            assert!(!super::allowed(path));
        }
    }
}
