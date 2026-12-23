use super::*;

#[test]
fn resolves_native_backends_with_fallbacks() {
    let avail: Vec<String> = ["auto", "directx12", "directx11", "metal", "vulkan", "opengl", "software"].iter().map(|s| (*s).into()).collect();
    assert_eq!(resolve_backend("vulkan", true, Tier::Full, 80, &avail), "vulkan");
    assert_eq!(resolve_backend("directx12", true, Tier::Full, 80, &avail), "directx12");
    assert_eq!(resolve_backend("directx12", false, Tier::Full, 80, &avail), "software");
    assert_eq!(resolve_backend("software", true, Tier::Full, 100, &avail), "software");
    let auto_hi = resolve_backend("auto", true, Tier::Manual, 100, &avail);
    if cfg!(target_os = "macos") {
        assert_eq!(auto_hi, "metal");
        let no_metal: Vec<String> = ["auto", "opengl", "software"].iter().map(|s| (*s).into()).collect();
        assert_eq!(resolve_backend("auto", true, Tier::Manual, 100, &no_metal), "opengl");
    } else if cfg!(windows) {
        assert_eq!(auto_hi, "directx11");
    } else {
        assert_eq!(auto_hi, "vulkan");
    }
}

#[test]
fn webview_args_scale_with_features_and_backend() {
    let perf = Performance {
        vsync: false,
        background_mode: "off".into(),
        ..Performance::default()
    };
    let mut b = Budget::minimal();
    b.io_threads = 12;
    b.cache_mb = 4096;
    b.intensity = 100;

    let dx12 = webview_args_for(&perf, &b, "directx12");
    assert!(dx12.contains("--use-angle=d3d11on12"));
    assert!(dx12.contains("--enable-gpu-rasterization"));
    assert_eq!(dx12.contains("--enable-zero-copy"), !cfg!(windows));
    assert!(dx12.contains("--disable-gpu-vsync"));
    assert!(dx12.contains("--disable-frame-rate-limit"));
    assert!(dx12.contains("--num-raster-threads=12"));
    assert!(dx12.contains("--force-gpu-mem-available-mb=2048"));
    assert!(dx12.contains("--disable-renderer-backgrounding"));

    let vk = webview_args_for(&perf, &b, "vulkan");
    assert!(vk.contains("--use-angle=vulkan"));
    assert!(vk.contains("DefaultANGLEVulkan"));

    let sw = webview_args_for(&perf, &b, "software");
    assert!(sw.contains("swiftshader"));
    assert!(sw.contains("--disable-gpu"));
    assert!(sw.contains("--optimize-for-size"));

    // Everyday / high preset keeps responsive JIT and healthy GPU staging without single-renderer bottlenecks.
    b.io_threads = 16;
    b.cache_mb = 384;
    b.intensity = 80;
    let active = webview_args_for(&Performance::default(), &b, "directx11");
    assert!(active.contains("--num-raster-threads=6"));
    assert!(!active.contains("--force-gpu-mem-available-mb=256"));
    assert!(!active.contains("--renderer-process-limit=1"));
    assert!(!active.contains("--optimize-for-size"));

    // Strictly low / battery tiers retain single-renderer and optimize-for-size memory throttling.
    b.io_threads = 4;
    b.cache_mb = 128;
    b.intensity = 20;
    let lean = webview_args_for(&Performance::default(), &b, "directx12");
    assert!(lean.contains("--num-raster-threads=2"));
    assert!(lean.contains("--force-gpu-mem-available-mb=128"));
    assert!(lean.contains("--renderer-process-limit=1"));
    assert!(lean.contains("--optimize-for-size"));
}

#[test]
fn probes_host_backends_and_adapters_without_crashing() {
    let backends = available_backends();
    assert!(backends.contains(&"auto".to_string()));
    assert!(backends.contains(&"software".to_string()));
    let _ = detect_adapters();
}

#[test]
fn unknown_requested_backend_falls_back_cleanly_within_budget() {
    let avail: Vec<String> = ["auto", "vulkan", "software"].iter().map(|s| (*s).into()).collect();
    crate::test_strict::strict_budget_ms("rendering.fallback_10k", 80, || {
        for _ in 0..10_000 {
            let b = resolve_backend("nonexistent_gpu", true, Tier::Balanced, 50, &avail);
            assert!(!b.is_empty());
            assert!(avail.contains(&b) || b == "software");
        }
    });
}

#[test]
fn merge_webview_args_strips_stale_managed_flags_and_keeps_custom_ones() {
    let stale = "--use-angle=d3d11on12 --enable-features=D3D12VideoDecoder --enable-zero-copy --enable-native-gpu-memory-buffers --custom-flag=1 --disable-features=Old --force-gpu-mem-available-mb=256 --custom-flag=1";
    let fresh = "--use-angle=d3d11 --ignore-gpu-blocklist --enable-gpu-rasterization --num-raster-threads=4";
    let merged = merge_webview_args(stale, fresh);
    assert_eq!(
        merged,
        "--custom-flag=1 --use-angle=d3d11 --ignore-gpu-blocklist --enable-gpu-rasterization --num-raster-threads=4"
    );
    assert!(!merged.contains("d3d11on12"));
    assert!(!merged.contains("zero-copy"));
    assert!(!merged.contains("force-gpu-mem-available-mb"));
}
