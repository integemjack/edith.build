fn main() {
    println!("cargo:rerun-if-env-changed=EDITH_DESKTOP_TAG");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new().set_icon("assets/icon.ico").set("ProductName", "EDITH").set("FileDescription", "EDITH").compile().expect("放不进图标");
}
