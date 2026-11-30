// Finding the libmpv bundle, for the build scripts of zapper-mpv and zapper-server, which both
// `include!` this file: one copy of where it is and how the executables find it at run time.
// The including script brings `std::path::{Path, PathBuf}` into scope.

/// zapper's own LGPL libmpv and FFmpeg: the archive `scripts/fetch-libmpv.sh` (or, on Windows,
/// `tools/fetch-libmpv.ps1`) unpacks into `lib/<platform>/` at the top of the workspace, made by
/// `scripts/build-libmpv.sh` (docs/licensing.md), or another directory of the same shape named by
/// `ZAPPER_LIBMPV_DIR`. zapper-mpv links libmpv from it, and zapper-server's remuxers FFmpeg's
/// libraries.
///
/// When it is there, its `link/` goes first on the link path (libmpv2-sys only asks for `mpv`,
/// the remuxer for `avformat` and the rest), and the executables are told where its `runtime/`
/// libraries will be when they run:
///
/// - Linux: `$ORIGIN/../lib/zapper`, where a package installs them beside `/usr/bin/zapper-server`;
/// - macOS: `@executable_path/../Frameworks`, an app bundle's;
/// - Windows: beside the executable, where Windows looks first anyway.
///
/// So that `cargo run`, the harnesses and a release binary run from `target/` too, the runtime
/// libraries are copied to that same place relative to cargo's output, and a debug build also
/// records the fetched directory itself (for the test binaries, which live one level deeper).
/// A release build never records a path from the build machine.
///
/// Returns the directory, or None when nothing has been fetched (see [`without_bundle`]).
fn bundle() -> Option<PathBuf> {
    println!("cargo:rerun-if-env-changed=ZAPPER_LIBMPV_DIR");
    println!("cargo:rerun-if-env-changed=ZAPPER_SYSTEM_LIBMPV");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    // The static zapper-server for Linux links its own FFmpeg (`static_ffmpeg`), never the
    // shared bundle, which is glibc's.
    if musl() {
        return None;
    }
    let (platform, linkable, beside) = match (os.as_str(), arch.as_str()) {
        ("linux", "x86_64") => ("linux-x86_64", "libmpv.so", "lib/zapper"),
        // tools/fetch-libmpv.ps1 makes the import libraries MSVC links with.
        ("windows", "x86_64") => ("windows-x86_64", "mpv.lib", ""),
        ("macos", "aarch64") => ("macos-arm64", "libmpv.dylib", "Frameworks"),
        ("macos", "x86_64") => ("macos-x86_64", "libmpv.dylib", "Frameworks"),
        _ => return None,
    };
    let dir = std::env::var_os("ZAPPER_LIBMPV_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../lib").join(platform)
        });
    // Watched through its parent, which fetch-libmpv changes whenever it unpacks one: watching
    // a path that doesn't exist yet would rerun this script, and rebuild the crate, every time.
    if let Some(parent) = dir.parent() {
        let _ = std::fs::create_dir_all(parent);
        println!("cargo:rerun-if-changed={}", parent.display());
    }
    let link = dir.join("link");
    let runtime = dir.join("runtime");
    if !link.join(linkable).exists() {
        return None;
    }
    println!("cargo:rerun-if-changed={}", runtime.display());

    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    println!("cargo:rustc-link-search=native={}", link.display());
    match os.as_str() {
        "linux" => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib/zapper");
            if !release {
                println!("cargo:rustc-link-arg=-Wl,-rpath,{}", runtime.display());
            }
        }
        "macos" => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
            if !release {
                println!("cargo:rustc-link-arg=-Wl,-rpath,{}", runtime.display());
            }
        }
        _ => {}
    }

    // OUT_DIR is <target>/[<triple>/]<profile>/build/<package>-<hash>/out, or, since cargo's
    // newer build-dir layout (Rust 1.100), <profile>/build/<package>/<hash>/out: the nearest
    // `build` above it sits in <profile>, where the executables are, either way. `beside` is
    // relative to the directory above <profile>. (Counting levels broke when the layout gained
    // one: the copies landed in <profile> instead of beside it, and macOS's zapper-server could
    // not load FFmpeg.)
    let profile_dir = std::env::var_os("OUT_DIR").map(PathBuf::from).and_then(|out| {
        out.ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "build"))
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    });
    let to = profile_dir.and_then(|p| {
        if beside.is_empty() {
            Some(p)
        } else {
            p.parent().map(|t| t.join(beside))
        }
    });
    if let (Some(to), Ok(entries)) = (to, std::fs::read_dir(&runtime)) {
        for e in entries.flatten() {
            let dst = to.join(e.file_name());
            copy_if_stale(&e.path(), &dst);
            // Watching each copy too: a build cache restores the build script's output but not
            // the copies beside the executables, and cargo reruns a script whose watched file
            // is missing, so the copies come back (macOS CI's scheduled run lost them).
            println!("cargo:rerun-if-changed={}", dst.display());
        }
    }
    Some(dir)
}

/// With nothing fetched, a debug build falls back to the system's libmpv or FFmpeg, with a
/// warning; a release build refuses, unless `ZAPPER_SYSTEM_LIBMPV=1` says linking the system's
/// is the point (a distribution's own package).
fn without_bundle(what: &str) {
    if std::env::var("ZAPPER_SYSTEM_LIBMPV").as_deref() == Ok("1") {
        return;
    }
    let msg = format!("{what} isn't fetched (run `just fetch-libmpv`, docs/licensing.md)");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    if release || std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        panic!("{msg}; ZAPPER_SYSTEM_LIBMPV=1 links the system's instead");
    }
    println!("cargo:warning={msg}; linking the system's instead");
}

/// Building for musl: the static zapper-server for Linux, one file with nothing to load.
fn musl() -> bool {
    std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("musl")
}

fn copy_if_stale(src: &Path, dst: &Path) {
    let stale = match (std::fs::metadata(src), std::fs::metadata(dst)) {
        (Ok(s), Ok(d)) => s.len() != d.len() || s.modified().ok() > d.modified().ok(),
        (Ok(_), Err(_)) => true,
        _ => false,
    };
    if !stale {
        return;
    }
    let copied = dst
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(src, dst).map(|_| ()));
    if let Err(e) = copied {
        println!("cargo:warning=could not copy {} to {}: {e}", src.display(), dst.display());
    }
}
