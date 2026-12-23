use super::*;
use windows::Win32::UI::Shell::DROPFILES;

#[test]
fn wanted_rejects_null_and_foreign_formats_safely() {
    assert!(!wanted(std::ptr::null()));
    let wrong_fmt = FORMATETC {
        cfFormat: 1, // CF_TEXT
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    assert!(!wanted(&wrong_fmt));

    let right = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    assert!(wanted(&right));
}

#[test]
fn hglobal_builds_valid_double_nul_unicode_dropfiles_and_frees_cleanly() {
    let list = PathList {
        paths: vec![
            PathBuf::from(r"\\nas\Share\résumé_日.txt"),
            PathBuf::from(r"\\nas\Share\two.bin"),
        ],
    };
    let hg = crate::test_strict::strict_ok("netdrag.hglobal", list.hglobal());
    unsafe {
        let ptr = GlobalLock(hg) as *const u8;
        assert!(!ptr.is_null());
        let df = std::ptr::read_unaligned(ptr as *const DROPFILES);
        let p_files = df.pFiles;
        let f_wide = df.fWide.0;
        assert_eq!(p_files, 20);
        assert_eq!(f_wide, 1);

        let wide_slice = std::slice::from_raw_parts(
            ptr.add(20) as *const u16,
            r"\\nas\Share\résumé_日.txt".encode_utf16().count()
                + 1
                + r"\\nas\Share\two.bin".encode_utf16().count()
                + 2,
        );
        assert_eq!(&wide_slice[wide_slice.len() - 2..], &[0, 0]);
        let decoded = String::from_utf16_lossy(wide_slice);
        assert!(decoded.contains("résumé_日.txt"));
        assert!(decoded.contains("two.bin"));
        let _ = GlobalUnlock(hg);
        let _ = GlobalFree(Some(hg));
    }

    // 1,000-path drag payload builds within tight latency budget and frees cleanly.
    let many = PathList {
        paths: (0..1_000).map(|i| PathBuf::from(format!(r"\\server\share\item_{i:04}.dat"))).collect(),
    };
    crate::test_strict::strict_budget_ms("netdrag.1k_paths", 40, || {
        let hg = crate::test_strict::strict_ok("netdrag.1k_hglobal", many.hglobal());
        unsafe {
            let _ = GlobalFree(Some(hg));
        }
    });
}
