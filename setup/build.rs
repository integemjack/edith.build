fn main() {
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    println!("cargo:rerun-if-env-changed=EDITH_DESKTOP_TAG");
    #[cfg(windows)]
    {
        // 名字里带 setup、又没写明不要管理员的，Windows 会自己弹框要
        let manifest = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
</assembly>"#;
        let mut about = winresource::WindowsResource::new();
        about.set_icon("../assets/icon.ico").set_manifest(manifest).set("ProductName", "EDITH").set("FileDescription", "EDITH 安装程序");
        if let Ok(tag) = std::env::var("EDITH_DESKTOP_TAG") {
            about.set("ProductVersion", tag.trim_start_matches('v'));
        }
        about.compile().expect("放不进图标");
    }
}
