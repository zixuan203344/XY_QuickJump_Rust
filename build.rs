use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
    for (resource, binary) in [
        ("assets/icon.rc", "xy-quickjump"),
        ("assets/core.rc", "xy-quickjump-core"),
    ] {
        embed_resource::compile_for(resource, [binary], embed_resource::NONE)
            .manifest_required()
            .expect("编译程序图标需要 Windows SDK");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let dest = out.ancestors().nth(3).unwrap().join("plugin");
    fs::create_dir_all(&dest).unwrap();
    for file in ["get_tabs.lua", "Everything64.dll"] {
        fs::copy(PathBuf::from("assets").join(file), dest.join(file)).unwrap();
    }
}
