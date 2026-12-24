fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=../../assets/rovora.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/rovora.ico").set("ProductName", "RoVora Studio").set("FileDescription", "RoVora Studio");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=The icon was not embedded: {e}");
        }
    }
}
