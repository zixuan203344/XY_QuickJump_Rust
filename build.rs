use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets");
    // Local-only PNGs are included by the GUI, never by the background core.
    let codes = PathBuf::from("赞赏码、捐赠码");
    println!("cargo:rerun-if-changed={}", codes.display());
    for (flag, name) in [("wechat_code", "微信.png"), ("alipay_code", "支付宝.png")] {
        println!("cargo:rustc-check-cfg=cfg({flag})");
        if codes.join(name).is_file() {
            println!("cargo:rustc-cfg={flag}");
        }
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("quickjump-version.h"),format!(
        "#define QJ_VERSION_PARTS {},{},{},0\n#define QJ_VERSION \"{}\"\n#define QJ_AUTHOR \"{}\"\n",
        env!("CARGO_PKG_VERSION_MAJOR"),env!("CARGO_PKG_VERSION_MINOR"),env!("CARGO_PKG_VERSION_PATCH"),
        env!("CARGO_PKG_VERSION"),env!("CARGO_PKG_AUTHORS"),
    )).expect("生成 Windows 版本信息失败");
    for (resource, binary) in [
        ("assets/icon.rc", "XYJump"),
        ("assets/core.rc", "XYJumpCore"),
    ] {
        embed_resource::compile_for(
            resource,
            [binary],
            embed_resource::ParamsIncludeDirs([out.as_path()]),
        )
        .manifest_required()
        .expect("编译程序图标需要 Windows SDK");
    }
    let dest = out.ancestors().nth(3).unwrap().join("plugin");
    fs::create_dir_all(&dest).unwrap();
    for file in ["get_tabs.lua", "Everything64.dll"] {
        fs::copy(PathBuf::from("assets").join(file), dest.join(file)).unwrap();
    }
}
