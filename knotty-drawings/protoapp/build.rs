/// The commit this build was made from and that commit's date, for the app's
/// Stats tab: `abc1234 2026-12-24`, with `+changes` when the tree is modified.
fn build_label() -> String {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").args(args).output().ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let Some(commit) = git(&["log", "-1", "--format=%h %cs"]) else {
        return "unknown".into();
    };
    let modified = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    if modified { format!("{commit} +changes") } else { commit }
}

fn main() {
    println!("cargo:rustc-env=KNOTTY_BUILD={}", build_label());
    // The reflog changes on every commit and checkout.
    println!("cargo:rerun-if-changed=../../.git/logs/HEAD");
    println!("cargo:rustc-check-cfg=cfg(sparkle_loop_demo)");
    println!("cargo:rerun-if-env-changed=KNOTTY_SPARKLE_LOOP_RS");
    if let Some(path) = std::env::var_os("KNOTTY_SPARKLE_LOOP_RS") {
        assert!(std::env::var_os("KNOTTY_NATIVE_CURVE_RS").is_some());
        println!(
            "cargo:rerun-if-changed={}",
            std::path::Path::new(&path).display()
        );
        println!("cargo:rustc-cfg=sparkle_loop_demo");
    }
    println!("cargo:rustc-check-cfg=cfg(native_curve_demo)");
    println!("cargo:rerun-if-env-changed=KNOTTY_NATIVE_CURVE_RS");
    if let Some(path) = std::env::var_os("KNOTTY_NATIVE_CURVE_RS") {
        println!(
            "cargo:rerun-if-changed={}",
            std::path::Path::new(&path).display()
        );
        println!("cargo:rustc-cfg=native_curve_demo");
    }
}
