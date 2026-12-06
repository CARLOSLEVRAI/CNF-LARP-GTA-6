//! Compiles D3D12 Memory Allocator and the layer's two C functions over it (`d3d12ma/`), for
//! `src/texheap.rs`. Only a Windows target has D3D12.

fn main() {
    println!("cargo:rerun-if-changed=d3d12ma");
    // The build the performance panel names: the commit's date and its short hash.
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default()
    };
    // What a new commit changes: HEAD, the branch it names and the packed refs. (Where git keeps
    // them is asked of git: in a worktree `.git` is a file, and with no git there is no such path;
    // a path watched that is missing makes cargo run this script at every build.)
    let watch = |name: &str| {
        let path = git(&["rev-parse", "--git-path", name]);
        if !path.is_empty() && std::path::Path::new(&path).exists() {
            println!("cargo:rerun-if-changed={path}");
        }
    };
    watch("HEAD");
    watch("packed-refs");
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]).strip_prefix("refs/") {
        watch(&format!("refs/{branch}"));
    }
    let date = git(&["log", "-1", "--format=%cd", "--date=format:%Y.%m.%d"]);
    let hash = git(&["rev-parse", "--short", "HEAD"]);
    let build = if hash.is_empty() { env!("CARGO_PKG_VERSION").to_owned() } else { format!("{date} {hash}") };
    println!("cargo:rustc-env=LARP_BUILD={build}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include("d3d12ma")
        .file("d3d12ma/D3D12MemAlloc.cpp")
        .file("d3d12ma/shim.cpp")
        .warnings(false)
        .compile("larp_d3d12ma");
}
